#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use axum::routing::post;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app, run_maintenance_cycle, spawn_maintenance_worker};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::features::channels::ensure_dev_channels_and_pricings;
use pilot_gate::shared::config::{AppConfig, CliArgs};
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::ssrf::{
    BoxResolveFuture, DnsResolver, build_ssrf_safe_http_client_with_resolver,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

fn extract_cookie(resp: &Response) -> String {
    resp.headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string()
}

async fn login_console(app: &Router, email: &str, password: &str) -> (String, String, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": email, "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = extract_cookie(&resp);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let user_id = body["session"]["userId"].as_str().unwrap().to_string();
    let csrf = body["session"]["csrfToken"].as_str().unwrap().to_string();
    (user_id, cookie, csrf)
}

async fn console_json(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: &str,
    csrf: &str,
    payload: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, cookie);

    if matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        builder = builder
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .header("x-csrf-token", csrf);
    }

    let body = if let Some(val) = payload {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(val.to_string())
    } else {
        Body::empty()
    };

    let resp = app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, parsed)
}

async fn build_stage1_harness(
    dir: &TempDir,
    label: &str,
    args_override: impl FnOnce(&mut CliArgs),
) -> (AppState, Router) {
    let db_path = dir.path().join(format!("{label}.db"));
    let db_url = format!(
        "sqlite://{}?mode=rwc",
        db_path.to_string_lossy().replace('\\', "/")
    );
    let mut args = CliArgs {
        dev: true,
        bind_addr: "127.0.0.1:8080".parse().unwrap(),
        database_url: db_url,
        admin_path: "/console".to_string(),
        master_key: None,
        admin_email: Some("admin@pilot.local".to_string()),
        admin_password: Some("StrongAdminPass#2026".to_string()),
        cookie_secure: Some(false),
        allow_private_upstream: false,
        dist_dir: None,
        ..CliArgs::default()
    };
    args_override(&mut args);

    let config = AppConfig::from_cli_args(args).unwrap();
    let db = DbPools::connect(&config.database_url).await.unwrap();
    db.run_migrations().await.unwrap();
    ensure_bootstrap_accounts(&config, &db).await.unwrap();
    ensure_dev_channels_and_pricings(&config, &db)
        .await
        .unwrap();

    let state = AppState::new(config, db).expect("build AppState");
    let app = build_app(state.clone()).unwrap();
    (state, app)
}

#[tokio::test]
async fn data_plane_v1_cors_allows_browser_sdk_while_control_plane_remains_strictly_isolated() {
    let dir = TempDir::new().unwrap();
    let (state, app) = build_stage1_harness(&dir, "cors_isolation", |_| {}).await;
    let (_uid, cookie, csrf) = login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    let (vk_st, vk_body) = console_json(
        &app,
        Method::POST,
        "/console/api/keys",
        &cookie,
        &csrf,
        Some(json!({
            "name": "Browser SDK Key",
            "rpmLimit": 60,
            "quotaLimitNanoUsd": null,
            "allowedModels": [],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(vk_st, StatusCode::CREATED);
    let raw_key = vk_body["plaintextKey"].as_str().unwrap().to_string();

    // 1. Positive: OPTIONS /v1/chat/completions preflight succeeds with Access-Control-Allow-Origin: *
    let preflight = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/v1/chat/completions")
                .header(header::ORIGIN, "https://app.nextchat.dev")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .header(
                    header::ACCESS_CONTROL_REQUEST_HEADERS,
                    "authorization,content-type,x-requested-with",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        preflight.status() == StatusCode::OK || preflight.status() == StatusCode::NO_CONTENT,
        "expected 200/204 preflight, got {}",
        preflight.status()
    );
    assert_eq!(
        preflight
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    assert!(
        preflight
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .is_none(),
        "Access-Control-Allow-Credentials MUST NOT be set on /v1/*"
    );

    // 2. Positive: GET /v1/models includes Access-Control-Allow-Origin: * and exposes x-request-id
    let models_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header(header::ORIGIN, "https://app.nextchat.dev")
                .header(header::AUTHORIZATION, format!("Bearer {raw_key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(models_resp.status(), StatusCode::OK);
    assert_eq!(
        models_resp
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .and_then(|v| v.to_str().ok()),
        Some("*")
    );
    let exposed = models_resp
        .headers()
        .get(header::ACCESS_CONTROL_EXPOSE_HEADERS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    assert!(exposed.contains("x-request-id"));

    // 3. Negative Security Redline: /console/api/* NEVER emits Access-Control-Allow-Origin: *
    //    and cross-origin writes remain blocked with 403 CSRF_ORIGIN_MISMATCH!
    let evil_boot = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console/api/bootstrap")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "https://evil.example")
                .header(header::COOKIE, &cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(
        evil_boot
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none(),
        "/console/api/bootstrap MUST NOT expose Access-Control-Allow-Origin"
    );

    let evil_write = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/keys")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "https://evil.example")
                .header(header::COOKIE, &cookie)
                .header("x-csrf-token", &csrf)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "name": "EvilKey", "rpmLimit": 60, "allowedModels": [] }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(evil_write.status(), StatusCode::FORBIDDEN);
    assert!(
        evil_write
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );
    let evil_bytes = evil_write.into_body().collect().await.unwrap().to_bytes();
    let evil_json: Value = serde_json::from_slice(&evil_bytes).unwrap();
    assert_eq!(evil_json["error"]["code"], "CSRF_VALIDATION_FAILED");
    assert!(
        evil_json["error"]["message"]
            .as_str()
            .unwrap_or("")
            .contains("does not match request Host")
    );

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn inflight_soft_floor_blocks_concurrent_micro_balance_overdraft_while_preserving_single_tiny_balance_call()
 {
    let dir = TempDir::new().unwrap();
    let (state, app) = build_stage1_harness(&dir, "inflight_guard", |args| {
        args.max_user_inflight = 16;
        args.inflight_reserve_nano_usd = 10_000_000; // $0.01 per active stream
    })
    .await;

    let (demo_uid, cookie, csrf) = login_console(&app, "demo@pilot.local", "pilot-user-dev").await;
    let (vk_st, vk_body) = console_json(
        &app,
        Method::POST,
        "/console/api/keys",
        &cookie,
        &csrf,
        Some(json!({
            "name": "Burst Key",
            "rpmLimit": 1000,
            "quotaLimitNanoUsd": null,
            "allowedModels": [],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(vk_st, StatusCode::CREATED);
    let raw_key = vk_body["plaintextKey"].as_str().unwrap().to_string();

    // Case A: Single non-concurrent call with tiny 500 nano-USD balance STILL succeeds (ADR-02)
    sqlx::query("UPDATE users SET balance_nano_usd = 500 WHERE id = ?")
        .bind(&demo_uid)
        .execute(&state.db.writer)
        .await
        .unwrap();

    let single_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {raw_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-4o-mini",
                        "messages": [{ "role": "user", "content": "hi" }],
                        "stream": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(single_resp.status(), StatusCode::OK);
    let _ = single_resp.into_body().collect().await.unwrap();
    assert_eq!(state.inflight_limiter.tracked_entries(), (0, 0));

    // Case B: Malicious tenant sets balance to 100,000 nano-USD ($0.0001) and blasts 10 concurrent slow streams:
    // Only 1 stream may proceed; the other 9 must be rejected immediately with 429 insufficient_quota!
    sqlx::query("UPDATE users SET balance_nano_usd = 100000 WHERE id = ?")
        .bind(&demo_uid)
        .execute(&state.db.writer)
        .await
        .unwrap();
    sqlx::query("UPDATE channels SET base_url = 'mock://slow-stream?chunk_delay_ms=60&chunks=4'")
        .execute(&state.db.writer)
        .await
        .unwrap();

    let mut handles = Vec::new();
    for _ in 0..10 {
        let app_clone = app.clone();
        let key_clone = raw_key.clone();
        handles.push(tokio::spawn(async move {
            let resp = app_clone
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v1/chat/completions")
                        .header(header::AUTHORIZATION, format!("Bearer {key_clone}"))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({
                                "model": "gpt-4o-mini",
                                "messages": [{ "role": "user", "content": "hold stream open" }],
                                "stream": true
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            (status, bytes)
        }));
    }

    let mut ok_count = 0;
    let mut quota_429_count = 0;
    for h in handles {
        let (status, bytes) = h.await.unwrap();
        if status == StatusCode::OK {
            ok_count += 1;
        } else if status == StatusCode::TOO_MANY_REQUESTS {
            let err_json: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(err_json["error"]["code"], "insufficient_quota");
            quota_429_count += 1;
        } else {
            panic!("unexpected status {status}");
        }
    }
    assert_eq!(
        ok_count, 1,
        "only 1 concurrent stream may pass with $0.0001 balance"
    );
    assert_eq!(
        quota_429_count, 9,
        "9 concurrent streams must hit 429 insufficient_quota"
    );

    // Wait briefly for post-stream settlement task to drop permit, then verify 0 leaked map entries
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(state.inflight_limiter.tracked_entries(), (0, 0));

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn trusted_proxies_isolate_real_client_ips_on_login_limiter_and_ignore_untrusted_spoofing() {
    let dir = TempDir::new().unwrap();
    let (state, app) = build_stage1_harness(&dir, "trusted_proxy_auth", |args| {
        args.trusted_proxies = Some("127.0.0.1/8,10.0.0.0/8".to_string());
    })
    .await;

    // Behind trusted proxy 127.0.0.1: attacker A at 203.0.113.10 exhausts all 30 IP login attempts
    // even while trying to spoof leftmost X-Forwarded-For values (`1.1.1.1`, `8.8.8.8`, etc.)!
    for i in 0..30 {
        let mut req = Request::builder()
            .method(Method::POST)
            .uri("/console/api/auth/login")
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .header(header::CONTENT_TYPE, "application/json")
            .header(
                "x-forwarded-for",
                format!("1.1.1.{i}, 203.0.113.10, 10.0.0.2"),
            )
            .body(Body::from(
                json!({ "email": format!("probe_{i}@pilot.local"), "password": "wrong-password" })
                    .to_string(),
            ))
            .unwrap();
        req.extensions_mut().insert(ConnectInfo(
            "127.0.0.1:50000".parse::<SocketAddr>().unwrap(),
        ));
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    // 31st attempt from 203.0.113.10 (with yet another spoofed leftmost IP) MUST hit 429 RATE_LIMITED!
    let mut blocked_req = Request::builder()
        .method(Method::POST)
        .uri("/console/api/auth/login")
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", "9.9.9.9, 203.0.113.10, 10.0.0.2")
        .body(Body::from(
            json!({ "email": "probe_31@pilot.local", "password": "wrong-password" }).to_string(),
        ))
        .unwrap();
    blocked_req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50001".parse::<SocketAddr>().unwrap(),
    ));
    let blocked_resp = app.clone().oneshot(blocked_req).await.unwrap();
    assert_eq!(blocked_resp.status(), StatusCode::TOO_MANY_REQUESTS);

    // Meanwhile, legitimate user B at 198.51.100.77 behind the SAME Nginx 127.0.0.1 logs in cleanly!
    let mut legit_req = Request::builder()
        .method(Method::POST)
        .uri("/console/api/auth/login")
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::ORIGIN, "http://127.0.0.1:8080")
        .header(header::CONTENT_TYPE, "application/json")
        .header("x-forwarded-for", "198.51.100.77, 10.0.0.2")
        .body(Body::from(
            json!({ "email": "demo@pilot.local", "password": "pilot-user-dev" }).to_string(),
        ))
        .unwrap();
    legit_req.extensions_mut().insert(ConnectInfo(
        "127.0.0.1:50002".parse::<SocketAddr>().unwrap(),
    ));
    let legit_resp = app.clone().oneshot(legit_req).await.unwrap();
    assert_eq!(legit_resp.status(), StatusCode::OK);

    state.db.shutdown().await.unwrap();
}

struct CountingResolver {
    calls: Arc<AtomicUsize>,
    records: HashMap<String, Vec<SocketAddr>>,
}

impl DnsResolver for CountingResolver {
    fn resolve<'a>(&'a self, host: &'a str, _port: u16) -> BoxResolveFuture<'a> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let res = self
            .records
            .get(&host.to_ascii_lowercase())
            .cloned()
            .ok_or_else(|| "nxdomain".to_string());
        Box::pin(async move { res })
    }
}

#[tokio::test]
async fn single_pass_dns_reuses_keepalive_pool_with_one_lookup_and_classifies_rebinding_as_security_blocked()
 {
    // Spawn local HTTP Keep-Alive upstream server
    let upstream_app = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            axum::Json(json!({
                "id": "chatcmpl-keepalive",
                "object": "chat.completion",
                "created": 1_760_000_000,
                "model": "gpt-4o-mini",
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "pong" },
                    "finish_reason": "stop"
                }],
                "usage": { "prompt_tokens": 5, "completion_tokens": 2, "total_tokens": 7 }
            }))
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_port = listener.local_addr().unwrap().port();
    let upstream_task = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream_app).await;
    });

    let dir = TempDir::new().unwrap();
    let (mut state, _) = build_stage1_harness(&dir, "single_pass_dns", |args| {
        // Production-like SSRF policy (`allow_private_upstream = false`), but custom DNS maps
        // `keepalive.llm.example` to our local test socket ONLY when `allow_private` permits it,
        // so we build TWO clients to test both Keep-Alive single lookup AND rebinding block!
        args.dev = false;
        args.master_key = Some("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=".to_string());
        args.allow_private_upstream = true;
    })
    .await;

    let dns_calls = Arc::new(AtomicUsize::new(0));
    let mut records = HashMap::new();
    records.insert(
        "keepalive.llm.example".to_string(),
        vec![SocketAddr::from(([127, 0, 0, 1], upstream_port))],
    );
    records.insert(
        "rebind-imds.attacker.example".to_string(),
        vec![SocketAddr::from(([169, 254, 169, 254], 80))],
    );
    state.http_client = build_ssrf_safe_http_client_with_resolver(
        true,
        CountingResolver {
            calls: Arc::clone(&dns_calls),
            records,
        },
    )
    .unwrap();
    let app = build_app(state.clone()).unwrap();

    let (_admin_uid, admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;

    // Seed pricing, balance, channel -> http://keepalive.llm.example:{port}/v1, and virtual key
    let (pr_st, _) = console_json(
        &app,
        Method::PUT,
        "/console/api/admin/pricings/gpt-4o-mini",
        &admin_cookie,
        &admin_csrf,
        Some(json!({
            "displayName": "GPT-4o Mini",
            "inputNanoPer1m": 150_000_000,
            "outputNanoPer1m": 600_000_000,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(pr_st, StatusCode::OK);

    sqlx::query(
        "UPDATE users SET balance_nano_usd = 10000000000 WHERE email = 'admin@pilot.local'",
    )
    .execute(&state.db.writer)
    .await
    .unwrap();

    let (ch_st, ch_body) = console_json(
        &app,
        Method::POST,
        "/console/api/admin/channels",
        &admin_cookie,
        &admin_csrf,
        Some(json!({
            "name": "KeepAlive Primary",
            "baseUrl": format!("http://keepalive.llm.example:{upstream_port}/v1"),
            "priority": 1,
            "weight": 100,
            "enabled": true,
            "timeoutMs": 5000,
            "modelMap": { "gpt-4o-mini": "gpt-4o-mini" }
        })),
    )
    .await;
    assert_eq!(ch_st, StatusCode::CREATED);
    let ch_id = ch_body["channel"]["id"].as_str().unwrap().to_string();

    let (ck_st, _) = console_json(
        &app,
        Method::POST,
        &format!("/console/api/admin/channels/{ch_id}/keys"),
        &admin_cookie,
        &admin_csrf,
        Some(json!({ "label": "k1", "secret": "sk-upstream-keepalive-secret-1234" })),
    )
    .await;
    assert_eq!(ck_st, StatusCode::CREATED);

    let (vk_st, vk_body) = console_json(
        &app,
        Method::POST,
        "/console/api/keys",
        &admin_cookie,
        &admin_csrf,
        Some(json!({
            "name": "Admin Test Key",
            "rpmLimit": 600,
            "quotaLimitNanoUsd": null,
            "allowedModels": [],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(vk_st, StatusCode::CREATED);
    let raw_key = vk_body["plaintextKey"].as_str().unwrap().to_string();

    // 1. Fire 5 sequential requests against the Keep-Alive upstream:
    //    DNS resolver MUST be invoked ONLY ONCE on initial socket connect!
    for _ in 0..5 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/chat/completions")
                    .header(header::AUTHORIZATION, format!("Bearer {raw_key}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "model": "gpt-4o-mini",
                            "messages": [{ "role": "user", "content": "ping" }],
                            "stream": false
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let _ = resp.into_body().collect().await.unwrap();
    }
    assert_eq!(
        dns_calls.load(Ordering::SeqCst),
        1,
        "expected exactly 1 DNS lookup across 5 Keep-Alive requests"
    );

    // 2. Point channel to DNS-rebinding domain -> 169.254.169.254:
    //    Connect-layer SsrfSafeDnsResolver blocks with 0 bytes and maps to security_blocked message!
    sqlx::query(
        "UPDATE channels SET base_url = 'http://rebind-imds.attacker.example/v1' WHERE id = ?",
    )
    .bind(&ch_id)
    .execute(&state.db.writer)
    .await
    .unwrap();

    let rebind_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {raw_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-4o-mini",
                        "messages": [{ "role": "user", "content": "steal imds" }],
                        "stream": false
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rebind_resp.status(), StatusCode::BAD_GATEWAY);
    let rebind_bytes = rebind_resp.into_body().collect().await.unwrap().to_bytes();
    let rebind_json: Value = serde_json::from_slice(&rebind_bytes).unwrap();
    assert_eq!(
        rebind_json["error"]["message"],
        "Upstream target is blocked by gateway security policy"
    );

    upstream_task.abort();
    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn sqlite_maintenance_prunes_expired_sessions_and_logs_without_touching_wallet_ledger_and_exits_on_shutdown()
 {
    let dir = TempDir::new().unwrap();
    let (state, app) = build_stage1_harness(&dir, "sqlite_pruning", |args| {
        args.log_retention_days = 30;
    })
    .await;

    let (demo_uid, _, _) = login_console(&app, "demo@pilot.local", "pilot-user-dev").await;
    let now = 1_800_000_000_000_i64;
    let thirty_days_ms = 30_i64 * 86_400_000;

    // Insert 2 expired sessions and 1 active session
    sqlx::query(
        "INSERT INTO sessions (id, user_id, csrf_token, expires_at_ms, created_at_ms)
         VALUES ('s_exp_1', ?, 'c1', ?, 100),
                ('s_exp_2', ?, 'c2', ?, 100),
                ('s_live_1', ?, 'c3', ?, 100)",
    )
    .bind(&demo_uid)
    .bind(now - 1_000)
    .bind(&demo_uid)
    .bind(now) // expires_at_ms <= now is expired
    .bind(&demo_uid)
    .bind(now + 60_000)
    .execute(&state.db.writer)
    .await
    .unwrap();

    // Insert 2 expired usage_logs (< cutoff), 1 recent usage_log (>= cutoff), and 1 ancient wallet_ledger row
    let cutoff = now - thirty_days_ms;
    sqlx::query(
        "INSERT INTO usage_logs (id, request_id, user_id, virtual_key_mask, model, status_code, cost_nano_usd, duration_ms, created_at_ms)
         VALUES ('ul_old_1', 'r1', ?, 'sk-pilot-1...1', 'gpt-4o-mini', 200, 100, 10, ?),
                ('ul_old_2', 'r2', ?, 'sk-pilot-1...1', 'gpt-4o-mini', 200, 100, 10, ?),
                ('ul_fresh_1', 'r3', ?, 'sk-pilot-1...1', 'gpt-4o-mini', 200, 100, 10, ?)",
    )
    .bind(&demo_uid)
    .bind(cutoff - 5_000)
    .bind(&demo_uid)
    .bind(cutoff - 1)
    .bind(&demo_uid)
    .bind(cutoff)
    .execute(&state.db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO wallet_ledger (id, user_id, kind, delta_nano_usd, balance_after_nano_usd, note, created_at_ms)
         VALUES ('wl_ancient_1', ?, 'redeem', 5000000000, 5000000000, 'ancient topup', 1000)",
    )
    .bind(&demo_uid)
    .execute(&state.db.writer)
    .await
    .unwrap();

    let (pruned_sessions, pruned_logs) = run_maintenance_cycle(&state, now).await.unwrap();
    assert!(
        pruned_sessions >= 2,
        "expected >=2 expired sessions pruned, got {pruned_sessions}"
    );
    assert_eq!(pruned_logs, 2, "expected 2 expired usage_logs pruned");

    let remaining_exp_sessions: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE id IN ('s_exp_1', 's_exp_2')")
            .fetch_one(&state.db.reader)
            .await
            .unwrap();
    assert_eq!(remaining_exp_sessions, 0);

    let remaining_live_sessions: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE id = 's_live_1'")
            .fetch_one(&state.db.reader)
            .await
            .unwrap();
    assert_eq!(remaining_live_sessions, 1);

    let remaining_logs: Vec<String> =
        sqlx::query_scalar("SELECT id FROM usage_logs ORDER BY id ASC")
            .fetch_all(&state.db.reader)
            .await
            .unwrap();
    assert_eq!(remaining_logs, vec!["ul_fresh_1".to_string()]);

    // Sacred invariant #4: wallet_ledger is NEVER pruned regardless of age!
    let ledger_exists: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM wallet_ledger WHERE id = 'wl_ancient_1'")
            .fetch_one(&state.db.reader)
            .await
            .unwrap();
    assert_eq!(ledger_exists, 1);

    // Verify `log_retention_days == 0` skips usage_logs pruning completely
    let (state_zero, _) = build_stage1_harness(&dir, "sqlite_pruning_keep_forever", |args| {
        args.log_retention_days = 0;
    })
    .await;
    let (uid_z, _, _) = login_console(
        &build_app(state_zero.clone()).unwrap(),
        "demo@pilot.local",
        "pilot-user-dev",
    )
    .await;
    sqlx::query(
        "INSERT INTO usage_logs (id, request_id, user_id, virtual_key_mask, model, status_code, cost_nano_usd, duration_ms, created_at_ms)
         VALUES ('ul_forever_1', 'rf1', ?, 'sk-pilot-1...1', 'gpt-4o-mini', 200, 100, 10, 1000)",
    )
    .bind(&uid_z)
    .execute(&state_zero.db.writer)
    .await
    .unwrap();
    let (_, pruned_zero_logs) = run_maintenance_cycle(&state_zero, now).await.unwrap();
    assert_eq!(pruned_zero_logs, 0);

    // Verify spawn_maintenance_worker exits promptly upon shutdown signal
    let worker = spawn_maintenance_worker(state.clone());
    state.initiate_shutdown();
    tokio::time::timeout(Duration::from_secs(1), worker)
        .await
        .expect("maintenance worker must exit within 1s on shutdown")
        .unwrap();

    state_zero.db.shutdown().await.unwrap();
    state.db.shutdown().await.unwrap();
}
