#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::StreamExt;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::features::channels::ensure_dev_channels_and_pricings;
use pilot_gate::shared::config::{AppConfig, CliArgs};
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::money::{compute_usage_cost_nano_usd, estimate_tokens_from_bytes};
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

struct TestHarness {
    state: AppState,
    app: Router,
    admin_cookie: String,
    admin_csrf: String,
    demo_cookie: String,
    demo_csrf: String,
}

async fn spawn_harness(
    dir: &TempDir,
    db_label: &str,
    dev: bool,
    allow_private_upstream: bool,
) -> TestHarness {
    let db_path = dir.path().join(format!("{db_label}.db"));
    let db_url = format!(
        "sqlite://{}?mode=rwc",
        db_path.to_string_lossy().replace('\\', "/")
    );
    let args = CliArgs {
        dev,
        bind_addr: "127.0.0.1:8080".parse().unwrap(),
        database_url: db_url,
        admin_path: "/console".to_string(),
        master_key: if dev {
            None
        } else {
            Some("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=".to_string())
        },
        admin_email: Some("admin@pilot.local".to_string()),
        admin_password: Some("StrongAdminPass#2026".to_string()),
        cookie_secure: Some(false),
        allow_private_upstream,
        outbound_proxy: None,
        dist_dir: None,
        ..CliArgs::default()
    };

    let config = AppConfig::from_cli_args(args).unwrap();
    let db = DbPools::connect(&config.database_url).await.unwrap();
    db.run_migrations().await.unwrap();
    ensure_bootstrap_accounts(&config, &db).await.unwrap();
    ensure_dev_channels_and_pricings(&config, &db)
        .await
        .unwrap();

    let state = AppState::new(config, db).expect("build AppState");
    let app = build_app(state.clone()).unwrap();

    let (admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;

    // Ensure a tenant account exists in both dev and prod test modes
    let (demo_cookie, demo_csrf) = if dev {
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await
    } else {
        let (_, inv_body) = console_json(
            &app,
            Method::POST,
            "/console/api/admin/codes/invites",
            &admin_cookie,
            &admin_csrf,
            Some(json!({ "count": 1, "note": "prod tenant" })),
        )
        .await;
        let code = inv_body["codes"][0]["code"].as_str().unwrap().to_string();

        let reg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/console/api/auth/register")
                    .header(header::HOST, "127.0.0.1:8080")
                    .header(header::ORIGIN, "http://127.0.0.1:8080")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "email": "tenant@pilot.local",
                            "displayName": "Tenant",
                            "password": "StrongTenantPass#2026",
                            "inviteCode": code
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reg_resp.status(), StatusCode::CREATED);
        let cookie = extract_cookie(&reg_resp);
        let bytes = reg_resp.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        let csrf = body["session"]["csrfToken"].as_str().unwrap().to_string();
        let uid = body["session"]["userId"].as_str().unwrap().to_string();

        let _ = console_json(
            &app,
            Method::POST,
            &format!("/console/api/admin/tenants/users/{uid}/adjust-balance"),
            &admin_cookie,
            &admin_csrf,
            Some(json!({
                "deltaNanoUsd": 10_000_000_000_i64,
                "note": "Initial test grant"
            })),
        )
        .await;
        (cookie, csrf)
    };

    TestHarness {
        state,
        app,
        admin_cookie,
        admin_csrf,
        demo_cookie,
        demo_csrf,
    }
}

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

async fn login_console(app: &Router, email: &str, password: &str) -> (String, String) {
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
    let csrf = body["session"]["csrfToken"].as_str().unwrap().to_string();
    (cookie, csrf)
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

async fn create_subkey(
    h: &TestHarness,
    name: &str,
    rpm_limit: u32,
    quota_limit_nano_usd: Option<i64>,
    allowed_models: Vec<&str>,
) -> (String, String) {
    let (status, body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/keys",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({
            "name": name,
            "rpmLimit": rpm_limit,
            "quotaLimitNanoUsd": quota_limit_nano_usd,
            "allowedModels": allowed_models,
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    (
        body["key"]["id"].as_str().unwrap().to_string(),
        body["plaintextKey"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn get_v1_models_enforces_bearer_only_auth_account_status_and_allowlist_intersection() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_models", true, false).await;

    let (_unrestricted_id, unrestricted_key) =
        create_subkey(&h, "All Models", 60, None, vec![]).await;
    let (restricted_id, restricted_key) =
        create_subkey(&h, "Mini Only", 60, None, vec!["gpt-6.2-sol"]).await;

    // 1. Cookie without Bearer token MUST be rejected with 401 invalid_api_key
    let cookie_only_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header(header::COOKIE, &h.demo_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cookie_only_resp.status(), StatusCode::UNAUTHORIZED);
    let err_json: Value = serde_json::from_slice(
        &cookie_only_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(err_json["error"]["code"], "invalid_api_key");

    // 2. Unrestricted key sees all active seeded models routed by mock://deterministic
    let all_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header(header::AUTHORIZATION, format!("Bearer {unrestricted_key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(all_resp.status(), StatusCode::OK);
    let all_json: Value =
        serde_json::from_slice(&all_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(all_json["object"], "list");
    let all_ids: Vec<&str> = all_json["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| {
            assert_eq!(m["object"], "model");
            assert_eq!(m["owned_by"], "pilot-gate");
            assert!(m["created"].as_i64().is_some());
            m["id"].as_str().unwrap()
        })
        .collect();
    assert!(all_ids.contains(&"gpt-6.2-sol"));
    assert!(all_ids.contains(&"gpt-6.2-astra"));

    // 3. Restricted key sees ONLY intersection of allowlist and routable models
    let res_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header(header::AUTHORIZATION, format!("Bearer {restricted_key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res_resp.status(), StatusCode::OK);
    let res_json: Value =
        serde_json::from_slice(&res_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let res_ids: Vec<&str> = res_json["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(res_ids, vec!["gpt-6.2-sol"]);

    // 4. Disabled key -> 401 invalid_api_key
    let (patch_status, _) = console_json(
        &h.app,
        Method::PATCH,
        &format!("/console/api/keys/{restricted_id}"),
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({ "expectedVersion": 1, "enabled": false })),
    )
    .await;
    assert_eq!(patch_status, StatusCode::OK);

    let disabled_key_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header(header::AUTHORIZATION, format!("Bearer {restricted_key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled_key_resp.status(), StatusCode::UNAUTHORIZED);

    // 5. Disabled user account -> 401 or 403
    let demo_uid: String =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'demo@pilot.local'")
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();
    let (disable_u_status, _) = console_json(
        &h.app,
        Method::PATCH,
        &format!("/console/api/admin/tenants/users/{demo_uid}/status"),
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({ "status": "disabled" })),
    )
    .await;
    assert_eq!(disable_u_status, StatusCode::OK);

    let disabled_user_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header(header::AUTHORIZATION, format!("Bearer {unrestricted_key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(matches!(
        disabled_user_resp.status(),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
    ));

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn non_stream_and_stream_completions_settle_ceil_nano_usd_and_enforce_adr02_penetration_and_rpm()
 {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_billing_adr02", true, false).await;

    // Configure an ultra-fine paid model pricing to test ceiling nano-USD rounding
    let (p_status, _) = console_json(
        &h.app,
        Method::PUT,
        "/console/api/admin/pricings/gpt-6.2-sol",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "displayName": "GPT-6.2 Sol",
            "inputNanoPer1m": 150_000_000_i64,
            "outputNanoPer1m": 600_000_000_i64,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(p_status, StatusCode::OK);

    // Set demo user's wallet balance to a tiny positive amount (500 nano-USD) so first request
    // succeeds and slightly penetrates to <= 0, and second request is immediately blocked (ADR-02)!
    let demo_uid: String =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'demo@pilot.local'")
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();
    sqlx::query("UPDATE users SET balance_nano_usd = 500 WHERE id = ?")
        .bind(&demo_uid)
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    let (_vk_id, api_key) = create_subkey(&h, "ADR02 Key", 2, None, vec!["gpt-6.2-sol"]).await;

    // Disallowed model returns 403 model_not_allowed without consuming balance or RPM
    let forbidden_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-astra",
                        "messages": [{"role": "user", "content": "Forbidden model"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);
    let forbidden_body: Value = serde_json::from_slice(
        &forbidden_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(forbidden_body["error"]["code"], "model_not_allowed");

    // 1st allowed streaming request: client does NOT pass include_usage, proxy MUST auto-inject it!
    let stream_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": true,
                        "messages": [{"role": "user", "content": "Hello stream billing!"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream_resp.status(), StatusCode::OK);
    assert_eq!(
        stream_resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-cache, no-transform"
    );
    assert_eq!(
        stream_resp.headers().get("x-accel-buffering").unwrap(),
        "no"
    );
    assert!(
        stream_resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );

    let sse_text = String::from_utf8(
        stream_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(sse_text.contains("data: [DONE]\n\n"));
    assert!(
        sse_text.contains("\"usage\":"),
        "auto-injected stream_options.include_usage must yield tail usage chunk: {sse_text}"
    );

    // Extract exact usage from tail SSE chunk and verify exact ceiling nano-USD math
    let mut observed_usage = None;
    for line in sse_text.lines() {
        if let Some(rest) = line.strip_prefix("data:") {
            let trimmed = rest.trim();
            if trimmed != "[DONE]" && !trimmed.is_empty() {
                let v: Value = serde_json::from_str(trimmed).unwrap();
                if v["usage"].is_object() {
                    observed_usage = Some((
                        v["usage"]["prompt_tokens"].as_u64().unwrap(),
                        v["usage"]["completion_tokens"].as_u64().unwrap(),
                    ));
                }
            }
        }
    }
    let (pt, ct) = observed_usage.expect("tail usage must be present");
    let expected_cost = compute_usage_cost_nano_usd(pt, ct, 150_000_000, 600_000_000).unwrap();
    assert!(expected_cost > 500);

    let new_balance: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();
    assert_eq!(new_balance, 500 - expected_cost);
    assert!(new_balance < 0, "balance penetrated below 0 per ADR-02");

    // Verify usage_logs, wallet_ledger, virtual_keys.quota_used_nano_usd, and live_hub event
    let log_row = sqlx::query(
        "SELECT is_stream, status_code, prompt_tokens, completion_tokens, is_estimated_usage, cost_nano_usd
         FROM usage_logs WHERE user_id = ? ORDER BY created_at_ms DESC LIMIT 1",
    )
    .bind(&demo_uid)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(log_row.get::<i64, _>("is_stream"), 1);
    assert_eq!(log_row.get::<i64, _>("status_code"), 200);
    assert_eq!(log_row.get::<i64, _>("prompt_tokens"), pt as i64);
    assert_eq!(log_row.get::<i64, _>("completion_tokens"), ct as i64);
    assert_eq!(log_row.get::<i64, _>("is_estimated_usage"), 0);
    assert_eq!(log_row.get::<i64, _>("cost_nano_usd"), expected_cost);

    let ledger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM wallet_ledger WHERE user_id = ? AND kind = 'usage_charge' AND delta_nano_usd = ?",
    )
    .bind(&demo_uid)
    .bind(-expected_cost)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(ledger_count, 1);

    let key_used: i64 = sqlx::query_scalar(
        "SELECT quota_used_nano_usd FROM virtual_keys WHERE user_id = ? LIMIT 1",
    )
    .bind(&demo_uid)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(key_used, expected_cost);

    // 2nd request MUST be immediately blocked with 429 insufficient_quota (NO Retry-After header!)
    let blocked_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Should be blocked by ADR-02"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(blocked_resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(
        blocked_resp.headers().get(header::RETRY_AFTER).is_none(),
        "insufficient_quota must NOT include Retry-After header"
    );
    let blocked_json: Value =
        serde_json::from_slice(&blocked_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(blocked_json["error"]["type"], "insufficient_quota");
    assert_eq!(blocked_json["error"]["code"], "insufficient_quota");

    // Top up wallet and verify non-streaming completion + GCRA RPM rate limiting (rpm=2)
    sqlx::query("UPDATE users SET balance_nano_usd = 5000000000 WHERE id = ?")
        .bind(&demo_uid)
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    let ns_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": false,
                        "messages": [{"role": "user", "content": "Non-stream hello"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ns_resp.status(), StatusCode::OK);
    let ns_json: Value =
        serde_json::from_slice(&ns_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(ns_json["object"], "chat.completion");
    assert!(
        !ns_json["choices"][0]["message"]["content"]
            .as_str()
            .unwrap()
            .is_empty()
    );
    assert!(ns_json["usage"]["total_tokens"].as_u64().unwrap() > 0);

    // 3rd valid request within the same minute exceeds rpm_limit=2 -> 429 rate_limit_exceeded + Retry-After
    let rpm_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Exceed RPM"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rpm_resp.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(rpm_resp.headers().get(header::RETRY_AFTER).is_some());
    let rpm_json: Value =
        serde_json::from_slice(&rpm_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(rpm_json["error"]["code"], "rate_limit_exceeded");

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn pre_ttft_failover_handles_429_key_pool_rotation_500_cross_channel_fallback_and_all_fail_502()
 {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_failover", true, false).await;

    // Remove default seeded channel so we control exact channel topology
    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    // P1 channel: Key #1 fails with 429 (retry_after=25), Key #2 times out before TTFT (failtimeout)
    let (st_p1, p1_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "P1 Pool",
            "baseUrl": "mock://openai-sim?retry_after_secs=25",
            "priority": 1,
            "weight": 100,
            "timeoutMs": 1000,
            "modelMap": { "gpt-6.2-astra": "gpt-6.2-astra-p1-mapped" },
            "initialKeys": [
                { "label": "P1-Bad429", "secret": "sk-mock-fail429-key1" },
                { "label": "P1-Bad500", "secret": "sk-mock-fail500-key2" }
            ]
        })),
    )
    .await;
    assert_eq!(st_p1, StatusCode::CREATED);
    let p1_id = p1_body["channel"]["id"].as_str().unwrap().to_string();

    // P2 backup channel: healthy key succeeds!
    let (st_p2, p2_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "P2 Backup",
            "baseUrl": "mock://slow?ttft_ms=60",
            "priority": 2,
            "weight": 100,
            "modelMap": { "gpt-6.2-astra": "gpt-6.2-astra-p2-backup" },
            "initialKeys": [
                { "label": "P2-Healthy", "secret": "sk-mock-healthy-backup" }
            ]
        })),
    )
    .await;
    assert_eq!(st_p2, StatusCode::CREATED);
    let p2_name = p2_body["channel"]["name"].as_str().unwrap().to_string();

    let (_vk_id, api_key) = create_subkey(&h, "Failover Key", 60, None, vec![]).await;

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-astra",
                        "stream": false,
                        "messages": [{"role": "user", "content": "Test 2-hop failover"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: Value =
        serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(body["model"], "gpt-6.2-astra-p2-backup");

    // Verify both P1 keys were placed into cooldown and usage_log recorded failover_attempts = 2 + ttft >= 50ms
    let cooled_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM channel_keys WHERE channel_id = ? AND cooldown_until_ms IS NOT NULL AND consecutive_failures = 1",
    )
    .bind(&p1_id)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(cooled_count, 2);

    let log = sqlx::query(
        "SELECT channel_name, failover_attempts, ttft_ms, status_code FROM usage_logs ORDER BY created_at_ms DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(log.get::<String, _>("channel_name"), p2_name);
    assert_eq!(log.get::<i64, _>("failover_attempts"), 2);
    assert!(log.get::<i64, _>("ttft_ms") >= 50);
    assert_eq!(log.get::<i64, _>("status_code"), 200);

    // Now replace all channels with 3 failing candidates -> must return 502 upstream_error and log status_code=502, cost=0
    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let (st_fail_all, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "All Broken Pool",
            "baseUrl": "mock://error-500",
            "priority": 1,
            "weight": 100,
            "modelMap": {},
            "initialKeys": [
                { "label": "B1", "secret": "sk-broken-111111" },
                { "label": "B2", "secret": "sk-broken-222222" },
                { "label": "B3", "secret": "sk-broken-333333" }
            ]
        })),
    )
    .await;
    assert_eq!(st_fail_all, StatusCode::CREATED);

    let fail_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-astra",
                        "stream": true,
                        "messages": [{"role": "user", "content": "All fail"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fail_resp.status(), StatusCode::BAD_GATEWAY);
    let fail_json: Value =
        serde_json::from_slice(&fail_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(fail_json["error"]["code"], "upstream_error");

    let fail_log = sqlx::query(
        "SELECT status_code, cost_nano_usd, failover_attempts FROM usage_logs ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(fail_log.get::<i64, _>("status_code"), 502);
    assert_eq!(fail_log.get::<i64, _>("cost_nano_usd"), 0);
    assert!(fail_log.get::<i64, _>("failover_attempts") >= 2);

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn adr03_no_usage_and_midstream_drop_never_retry_backup_and_estimate_tokens_from_bytes() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_adr03_estimation", true, false).await;

    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    // P1: mock://drop-midstream (emits partial chunks then drops), P2: mock://default backup
    // ADR-03: Once P1 emits first chunk (TTFT), P2 MUST NEVER be called / spliced!
    for (name, url, prio) in [
        ("P1 Midstream Drop", "mock://drop-midstream", 1_i64),
        ("P2 Should Not Splice", "mock://default", 2_i64),
    ] {
        let (st, _) = console_json(
            &h.app,
            Method::POST,
            "/console/api/admin/channels",
            &h.admin_cookie,
            &h.admin_csrf,
            Some(json!({
                "name": name,
                "baseUrl": url,
                "priority": prio,
                "weight": 100,
                "modelMap": { "gpt-6.2-sol": "gpt-6.2-sol" },
                "initialKeys": [{ "label": "k", "secret": "sk-mock-valid-key-0001" }]
            })),
        )
        .await;
        assert_eq!(st, StatusCode::CREATED);
    }

    // Also add a dedicated model mapped to mock://no-usage
    let (st_nu, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "No Usage Channel",
            "baseUrl": "mock://no-usage",
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-6.2-astra": "gpt-6.2-astra" },
            "initialKeys": [{ "label": "k", "secret": "sk-mock-valid-key-0002" }]
        })),
    )
    .await;
    assert_eq!(st_nu, StatusCode::CREATED);

    let (_vk_id, api_key) = create_subkey(&h, "ADR03 Key", 60, None, vec![]).await;

    // Case 1: mock://drop-midstream -> 200 SSE with partial text, NO [DONE], NO P2 splice, estimated usage billed!
    let prompt_text = "SixteenBytesHere"; // 16 bytes -> 4 estimated prompt tokens
    let drop_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": true,
                        "messages": [{"role": "user", "content": prompt_text}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(drop_resp.status(), StatusCode::OK);
    let drop_sse = String::from_utf8(
        drop_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(!drop_sse.contains("data: [DONE]"));

    let drop_log = sqlx::query(
        "SELECT channel_name, is_estimated_usage, prompt_tokens, completion_tokens, cost_nano_usd, failover_attempts
         FROM usage_logs ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(
        drop_log.get::<String, _>("channel_name"),
        "P1 Midstream Drop"
    );
    assert_eq!(drop_log.get::<i64, _>("failover_attempts"), 0);
    assert_eq!(drop_log.get::<i64, _>("is_estimated_usage"), 1);
    assert_eq!(
        drop_log.get::<i64, _>("prompt_tokens"),
        estimate_tokens_from_bytes(prompt_text.len()) as i64
    );
    assert!(drop_log.get::<i64, _>("completion_tokens") > 0);
    assert!(drop_log.get::<i64, _>("cost_nano_usd") > 0);

    // Case 2: mock://no-usage -> finishes with [DONE] but omits usage chunk -> estimated usage billed!
    let nu_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-astra",
                        "stream": true,
                        "messages": [{"role": "user", "content": prompt_text}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(nu_resp.status(), StatusCode::OK);
    let nu_sse = String::from_utf8(
        nu_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(nu_sse.contains("data: [DONE]"));
    assert!(!nu_sse.contains("\"usage\":"));

    let nu_log = sqlx::query(
        "SELECT channel_name, is_estimated_usage, completion_tokens, cost_nano_usd
         FROM usage_logs ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(nu_log.get::<String, _>("channel_name"), "No Usage Channel");
    assert_eq!(nu_log.get::<i64, _>("is_estimated_usage"), 1);
    assert!(nu_log.get::<i64, _>("completion_tokens") > 0);
    assert!(nu_log.get::<i64, _>("cost_nano_usd") > 0);

    h.state.db.shutdown().await.unwrap();
}

#[derive(Clone)]
struct FakeUpstreamState {
    emitted_chunks: Arc<AtomicUsize>,
    saw_include_usage: Arc<AtomicUsize>,
}

async fn fake_tcp_upstream_handler(
    State(st): State<FakeUpstreamState>,
    headers: HeaderMap,
    Json(payload): Json<Value>,
) -> Response {
    let auth = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if auth != "Bearer sk-real-tcp-upstream-secret" {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({
                "error": { "message": format!("Upstream crash echoing secret {auth} and sk-leaked-upstream-9999") }
            })),
        )
            .into_response();
    }

    if payload["stream_options"]["include_usage"] == json!(true) {
        st.saw_include_usage.fetch_add(1, Ordering::SeqCst);
    }

    let model = payload["model"].as_str().unwrap_or("unknown").to_string();
    let slow_abort_mode = payload["messages"][0]["content"]
        .as_str()
        .unwrap_or("")
        .contains("SLOW_ABORT_TEST");

    if !payload["stream"].as_bool().unwrap_or(false) {
        return Json(json!({
            "id": "chatcmpl_tcp_1",
            "object": "chat.completion",
            "created": 1700000000,
            "model": model,
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "Real TCP non-stream reply" },
                "finish_reason": "stop"
            }],
            "usage": { "prompt_tokens": 10, "completion_tokens": 5, "total_tokens": 15 }
        }))
        .into_response();
    }

    let total_chunks = if slow_abort_mode { 30_usize } else { 3_usize };
    let delay = if slow_abort_mode {
        Duration::from_millis(80)
    } else {
        Duration::from_millis(5)
    };
    let counter = Arc::clone(&st.emitted_chunks);

    let stream = futures_util::stream::unfold(0_usize, move |idx| {
        let counter = Arc::clone(&counter);
        let model = model.clone();
        async move {
            if idx > total_chunks {
                return None;
            }
            if idx > 0 {
                tokio::time::sleep(delay).await;
            }
            if idx == total_chunks {
                return Some((
                    Ok::<Bytes, Infallible>(Bytes::from_static(b"data: [DONE]\n\n")),
                    idx + 1,
                ));
            }
            counter.fetch_add(1, Ordering::SeqCst);
            let chunk = format!(
                "data: {}\n\n",
                json!({
                    "id": "chatcmpl_tcp_stream",
                    "object": "chat.completion.chunk",
                    "created": 1700000000,
                    "model": model,
                    "choices": [{
                        "index": 0,
                        "delta": { "content": format!("chunk{idx} ") },
                        "finish_reason": null
                    }]
                })
            );
            Some((Ok(Bytes::from(chunk)), idx + 1))
        }
    });

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

#[tokio::test]
async fn real_tcp_axum_upstream_forwarding_client_drop_abort_settlement_and_prod_mock_rejection() {
    let dir = TempDir::new().unwrap();

    // Start a real local TCP Axum upstream server
    let fake_state = FakeUpstreamState {
        emitted_chunks: Arc::new(AtomicUsize::new(0)),
        saw_include_usage: Arc::new(AtomicUsize::new(0)),
    };
    let upstream_router = Router::new()
        .route("/v1/chat/completions", post(fake_tcp_upstream_handler))
        .with_state(fake_state.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let upstream_server = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream_router).await;
    });

    // Prod mode (`dev = false`) with `--allow-private-upstream = true`
    let h = spawn_harness(&dir, "s5_real_tcp", false, true).await;

    let (st_ch, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Local TCP vLLM",
            "baseUrl": format!("http://{upstream_addr}/v1"),
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-6.2-sol": "qwen2.5-coder-32b" },
            "initialKeys": [{ "label": "tcp-k1", "secret": "sk-real-tcp-upstream-secret" }]
        })),
    )
    .await;
    assert_eq!(st_ch, StatusCode::CREATED);

    let (_vk_id, api_key) = create_subkey(&h, "TCP Key", 60, None, vec![]).await;

    // 1. Real HTTP non-streaming forwarding rewrites model -> qwen2.5-coder-32b and settles exact usage
    let ns_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": false,
                        "messages": [{"role": "user", "content": "Hello real TCP"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ns_resp.status(), StatusCode::OK);
    let ns_json: Value =
        serde_json::from_slice(&ns_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(ns_json["model"], "qwen2.5-coder-32b");

    // 2. Client mid-stream Drop immediately cancels upstream slow stream (30 * 80ms = 2.4s full)
    // and settles already-emitted chunks within milliseconds!
    fake_state.emitted_chunks.store(0, Ordering::SeqCst);
    let started = Instant::now();
    let stream_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": true,
                        "messages": [{"role": "user", "content": "Run SLOW_ABORT_TEST now"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream_resp.status(), StatusCode::OK);
    assert_eq!(fake_state.saw_include_usage.load(Ordering::SeqCst), 1);

    let mut body_stream = stream_resp.into_body().into_data_stream();
    let first_frame = body_stream.next().await.unwrap().unwrap();
    let second_frame = body_stream.next().await.unwrap().unwrap();
    assert!(!first_frame.is_empty());
    assert!(!second_frame.is_empty());

    // Drop downstream body stream right after 2 chunks!
    drop(body_stream);
    assert!(
        started.elapsed() < Duration::from_millis(900),
        "dropping downstream stream must return immediately without waiting 2.4s"
    );

    // Wait briefly for Drop background settlement (<5ms) + TCP FIN propagation to fake upstream
    tokio::time::sleep(Duration::from_millis(200)).await;
    let emitted_after_drop = fake_state.emitted_chunks.load(Ordering::SeqCst);
    assert!(
        emitted_after_drop < 10,
        "upstream must stop generating chunks after client Drop, but emitted {emitted_after_drop}/30"
    );

    let abort_log = sqlx::query(
        "SELECT is_stream, is_estimated_usage, completion_tokens, cost_nano_usd, error_code
         FROM usage_logs ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(abort_log.get::<i64, _>("is_stream"), 1);
    assert_eq!(abort_log.get::<i64, _>("is_estimated_usage"), 1);
    assert!(abort_log.get::<i64, _>("completion_tokens") > 0);
    assert!(abort_log.get::<i64, _>("cost_nano_usd") > 0);

    // 3. Verify upstream error body secret redaction: never leak `sk-*` in 502 responses!
    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let (st_leak_ch, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Wrong Key TCP Upstream",
            "baseUrl": format!("http://{upstream_addr}/v1"),
            "priority": 1,
            "weight": 100,
            "modelMap": {},
            "initialKeys": [{ "label": "bad-k", "secret": "sk-wrong-upstream-key-secret" }]
        })),
    )
    .await;
    assert_eq!(st_leak_ch, StatusCode::CREATED);

    let leak_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Trigger upstream 500 with echoed key"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(leak_resp.status(), StatusCode::BAD_GATEWAY);
    let leak_body_str = String::from_utf8(
        leak_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(!leak_body_str.contains("sk-wrong-upstream-key-secret"));
    assert!(!leak_body_str.contains("sk-leaked-upstream-9999"));

    // 4. Defense-in-depth: even if `mock://` were somehow present in DB while `config.dev == false`,
    // proxy MUST reject it fail-closed with 502 upstream_error!
    sqlx::query("UPDATE channels SET base_url = 'mock://default'")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    sqlx::query("UPDATE channel_keys SET cooldown_until_ms = NULL, consecutive_failures = 0")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let prod_mock_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Sneaky mock in prod"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(prod_mock_resp.status(), StatusCode::BAD_GATEWAY);

    upstream_server.abort();
    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn midstream_and_inflight_virtual_key_deletion_preserves_billing_ledger_and_audit_logs() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_b1_midstream_delete_key", true, true).await;

    let demo_uid: String =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'demo@pilot.local'")
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();
    let initial_balance: i64 =
        sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
            .bind(&demo_uid)
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();

    let (vk_id, api_key) =
        create_subkey(&h, "Ephemeral Stream Key", 60, None, vec!["gpt-6.2-sol"]).await;

    // 1. Start streaming completion; first chunk commits HTTP 200 SSE before rest of stream runs
    let stream_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": true,
                        "messages": [{"role": "user", "content": "Delete key midstream test"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream_resp.status(), StatusCode::OK);

    let mut body_stream = stream_resp.into_body().into_data_stream();
    let first_chunk = body_stream.next().await.unwrap().unwrap();
    assert!(!first_chunk.is_empty());

    // Concurrently revoke/delete the virtual sub-key BEFORE stream finishes and settles!
    let (del_status, _) = console_json(
        &h.app,
        Method::DELETE,
        &format!("/console/api/keys/{vk_id}"),
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(del_status, StatusCode::NO_CONTENT);

    // Drain remaining SSE chunks so SettlingByteStream runs settle_completed_request
    while let Some(chunk_res) = body_stream.next().await {
        let _ = chunk_res.unwrap();
    }

    // Wallet MUST be debited, wallet_ledger MUST record usage_charge, and usage_logs MUST exist with virtual_key_id = NULL!
    let balance_after: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();
    assert!(
        balance_after < initial_balance,
        "deleting virtual key midstream must NEVER roll back wallet charge (initial={initial_balance}, after={balance_after})"
    );

    let settled_log = sqlx::query(
        "SELECT id, virtual_key_id, virtual_key_mask, cost_nano_usd, status_code
         FROM usage_logs WHERE user_id = ? ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
    )
    .bind(&demo_uid)
    .fetch_optional(&h.state.db.reader)
    .await
    .unwrap()
    .expect("usage_logs row must be persisted with virtual_key_id = NULL when key was deleted midstream");

    let log_id: String = settled_log.get("id");
    let logged_vk_id: Option<String> = settled_log.get("virtual_key_id");
    let logged_mask: String = settled_log.get("virtual_key_mask");
    let logged_cost: i64 = settled_log.get("cost_nano_usd");
    assert!(logged_vk_id.is_none());
    assert!(logged_mask.starts_with("sk-pilot-"));
    assert_eq!(logged_cost, initial_balance - balance_after);
    assert!(logged_cost > 0);

    let ledger_exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM wallet_ledger WHERE user_id = ? AND kind = 'usage_charge' AND ref_id = ?",
    )
    .bind(&demo_uid)
    .bind(&log_id)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(ledger_exists, 1);

    // 2. Also verify failed upstream attempt while virtual key is deleted mid-flight still writes usage_logs!
    let slow_fail_router = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            tokio::time::sleep(Duration::from_millis(120)).await;
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({ "error": { "message": "boom" } })),
            )
        }),
    );
    let fail_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let fail_addr = fail_listener.local_addr().unwrap();
    let fail_srv = tokio::spawn(async move {
        let _ = axum::serve(fail_listener, slow_fail_router).await;
    });

    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let (st_ch, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Slow Fail Upstream",
            "baseUrl": format!("http://{fail_addr}/v1"),
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-6.2-sol": "gpt-6.2-sol" },
            "initialKeys": [{ "label": "f1", "secret": "sk-slow-fail-secret" }]
        })),
    )
    .await;
    assert_eq!(st_ch, StatusCode::CREATED);

    let (vk_fail_id, api_fail_key) =
        create_subkey(&h, "Ephemeral Fail Key", 60, None, vec!["gpt-6.2-sol"]).await;

    let app_for_req = h.app.clone();
    let proxy_task = tokio::spawn(async move {
        app_for_req
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/chat/completions")
                    .header(header::AUTHORIZATION, format!("Bearer {api_fail_key}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "model": "gpt-6.2-sol",
                            "messages": [{"role": "user", "content": "Trigger slow 500"}]
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap()
    });

    tokio::time::sleep(Duration::from_millis(35)).await;
    let (del_fail_status, _) = console_json(
        &h.app,
        Method::DELETE,
        &format!("/console/api/keys/{vk_fail_id}"),
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(del_fail_status, StatusCode::NO_CONTENT);

    let fail_resp = proxy_task.await.unwrap();
    assert_eq!(fail_resp.status(), StatusCode::BAD_GATEWAY);

    let failed_log = sqlx::query(
        "SELECT virtual_key_id, status_code, error_code
         FROM usage_logs WHERE user_id = ? ORDER BY created_at_ms DESC, rowid DESC LIMIT 1",
    )
    .bind(&demo_uid)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(failed_log.get::<i64, _>("status_code"), 502);
    assert_eq!(failed_log.get::<String, _>("error_code"), "UPSTREAM_ERROR");
    assert!(
        failed_log
            .get::<Option<String>, _>("virtual_key_id")
            .is_none()
    );

    fail_srv.abort();
    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn upstream_errors_never_leak_non_sk_secrets_or_internal_topology_to_tenants_or_admin_last_error()
 {
    let dir = TempDir::new().unwrap();
    let non_sk_secret = "AIzaSyTestSecret99887766";
    let bearer_secret = "gsk_CustomProviderSecret4455";
    let azure_hex_secret = "a1b2c3d4e5f60123456789abcdef0123";

    let leak_router = Router::new().route(
        "/v1/chat/completions",
        post(move |headers: HeaderMap| async move {
            let auth = headers
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(json!({
                    "error": {
                        "message": format!(
                            "Internal node http://10.0.0.5:8080/v1/chat/completions rejected {auth}, key={non_sk_secret}, bearer Bearer {bearer_secret}, sub={azure_hex_secret}"
                        )
                    }
                })),
            )
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, leak_router).await;
    });

    let h = spawn_harness(&dir, "s5_b2_redaction", false, true).await;
    let (st_ch, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Gemini Compat Internal",
            "baseUrl": format!("http://{upstream_addr}/v1"),
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-6.2-sol": "gemini-2.5-flash" },
            "initialKeys": [{ "label": "gcp-k1", "secret": non_sk_secret }]
        })),
    )
    .await;
    assert_eq!(st_ch, StatusCode::CREATED);

    let _ = console_json(
        &h.app,
        Method::PUT,
        "/console/api/admin/pricings/gpt-6.2-sol",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "displayName": "GPT-6.2 Sol",
            "inputNanoPer1m": 150_000_000_i64,
            "outputNanoPer1m": 600_000_000_i64,
            "enabled": true
        })),
    )
    .await;

    let (_vk_id, api_key) = create_subkey(&h, "Redaction Check Key", 60, None, vec![]).await;

    let resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Trigger non-sk secret leak"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
    let tenant_body = String::from_utf8(
        resp.into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();

    // Tenant response MUST NOT contain any upstream secret OR internal topology / IP / port
    assert!(
        !tenant_body.contains(non_sk_secret),
        "leaked non-sk secret to tenant: {tenant_body}"
    );
    assert!(
        !tenant_body.contains(bearer_secret),
        "leaked bearer secret to tenant: {tenant_body}"
    );
    assert!(
        !tenant_body.contains(azure_hex_secret),
        "leaked hex secret to tenant: {tenant_body}"
    );
    assert!(
        !tenant_body.contains("10.0.0.5"),
        "leaked internal IP to tenant: {tenant_body}"
    );
    assert!(
        !tenant_body.contains("127.0.0.1"),
        "leaked loopback IP to tenant: {tenant_body}"
    );
    assert!(
        !tenant_body.contains(&upstream_addr.port().to_string()),
        "leaked internal port to tenant: {tenant_body}"
    );

    // Admin channel list `lastError` MUST also never contain plaintext secrets
    let (ch_status, ch_json) = console_json(
        &h.app,
        Method::GET,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(ch_status, StatusCode::OK);
    let last_err = ch_json["channels"][0]["keys"][0]["lastError"]
        .as_str()
        .expect("admin lastError should record redacted diagnostic");
    assert!(
        last_err.contains("500"),
        "admin diagnostic should preserve HTTP 500 status: {last_err}"
    );
    assert!(
        !last_err.contains(non_sk_secret),
        "admin lastError leaked non-sk secret: {last_err}"
    );
    assert!(
        !last_err.contains(bearer_secret),
        "admin lastError leaked bearer secret: {last_err}"
    );
    assert!(
        !last_err.contains(azure_hex_secret),
        "admin lastError leaked hex secret: {last_err}"
    );

    srv.abort();
    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn w2_chat_completions_accepts_3mib_payload_rejects_over_8mib_with_json_413_and_bounds_upstream_response()
 {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_w2_body_limits", true, true).await;
    let (_vk_id, api_key) = create_subkey(&h, "Large Body Key", 60, None, vec![]).await;

    // 1. 3 MiB valid OpenAI request (> Axum default 2 MiB, <= 8 MiB) MUST succeed!
    let three_mib_text = "A".repeat(3 * 1024 * 1024);
    let ok_3mib = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": false,
                        "messages": [{"role": "user", "content": three_mib_text}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_3mib.status(), StatusCode::OK);

    // 2. > 8 MiB request MUST return HTTP 413 with OpenAI JSON envelope (never plain text!)
    let over_8mib_text = "B".repeat(8 * 1024 * 1024 + 4096);
    let too_large = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": false,
                        "messages": [{"role": "user", "content": over_8mib_text}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(too_large.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let ct_413 = too_large
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(
        ct_413.contains("application/json"),
        "expected JSON 413 OpenAI envelope, got content-type: {ct_413}"
    );
    let err_413: Value =
        serde_json::from_slice(&too_large.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(err_413["error"]["code"], "request_too_large");

    // 3. Rogue non-stream upstream returning > 16 MiB body MUST be aborted and fail with 502!
    let huge_upstream = Router::new().route(
        "/v1/chat/completions",
        post(|| async {
            let one_mib = Bytes::from(vec![b'x'; 1024 * 1024]);
            let stream = futures_util::stream::iter(std::iter::repeat_n(
                Ok::<Bytes, Infallible>(one_mib),
                20,
            ));
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from_stream(stream))
                .unwrap()
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, huge_upstream).await;
    });

    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let (st_ch, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Huge Body Upstream",
            "baseUrl": format!("http://{addr}/v1"),
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-6.2-sol": "gpt-6.2-sol" },
            "initialKeys": [{ "label": "h1", "secret": "sk-huge-upstream-secret" }]
        })),
    )
    .await;
    assert_eq!(st_ch, StatusCode::CREATED);

    let bounded_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": false,
                        "messages": [{"role": "user", "content": "Trigger 20MiB non-stream response"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bounded_resp.status(), StatusCode::BAD_GATEWAY);

    srv.abort();
    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn w4_midstream_interruption_penalizes_upstream_key_cooldown_and_surfaces_in_error_logs_and_buckets()
 {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_w4_midstream_accounting", true, false).await;

    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let (st_ch, ch_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Drop Midstream Pool",
            "baseUrl": "mock://drop-midstream",
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-6.2-sol": "gpt-6.2-sol" },
            "initialKeys": [{ "label": "k1", "secret": "sk-mock-drop-midstream-1" }]
        })),
    )
    .await;
    assert_eq!(st_ch, StatusCode::CREATED);
    let key_id = ch_body["channel"]["keys"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (_vk_id, api_key) = create_subkey(&h, "W4 Key", 60, None, vec![]).await;

    let drop_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": true,
                        "messages": [{"role": "user", "content": "Hello midstream failure"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(drop_resp.status(), StatusCode::OK);
    let _ = drop_resp.into_body().collect().await.unwrap();

    // 1. Upstream key MUST have consecutive_failures = 1 and active cooldown (NOT reset to 0!)
    let key_row = sqlx::query(
        "SELECT consecutive_failures, cooldown_until_ms FROM channel_keys WHERE id = ?",
    )
    .bind(&key_id)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(key_row.get::<i64, _>("consecutive_failures"), 1);
    assert!(key_row.get::<Option<i64>, _>("cooldown_until_ms").is_some());

    // 2. GET /console/api/logs?status=error MUST include this interrupted stream; status=ok MUST exclude it!
    let (err_logs_st, err_logs_json) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?status=error",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(err_logs_st, StatusCode::OK);
    assert_eq!(err_logs_json["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        err_logs_json["items"][0]["errorCode"],
        "UPSTREAM_STREAM_INTERRUPTED"
    );

    let (ok_logs_st, ok_logs_json) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?status=ok",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(ok_logs_st, StatusCode::OK);
    assert_eq!(ok_logs_json["items"].as_array().unwrap().len(), 0);

    // 3. 14-day wallet buckets MUST count UPSTREAM_STREAM_INTERRUPTED in failedRequests!
    let (ov_st, ov_json) = console_json(
        &h.app,
        Method::GET,
        "/console/api/wallet/overview",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(ov_st, StatusCode::OK);
    let today_bucket = ov_json["buckets"].as_array().unwrap().last().unwrap();
    assert_eq!(today_bucket["requests"], 1);
    assert_eq!(today_bucket["failedRequests"], 1);

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn w11_zero_quota_expired_key_concurrent_billing_integrity_and_redirect_ssrf_defense() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "s5_w11_negative_matrix", true, true).await;

    let demo_uid: String =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'demo@pilot.local'")
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();

    // 1. Sub-key with quota_limit_nano_usd = Some(0) MUST be rejected before any upstream call
    let (_zero_id, zero_key) = create_subkey(&h, "Zero Quota Key", 60, Some(0), vec![]).await;
    let zero_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {zero_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Zero quota probe"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(zero_resp.status(), StatusCode::TOO_MANY_REQUESTS);
    let zero_json: Value =
        serde_json::from_slice(&zero_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(zero_json["error"]["code"], "insufficient_quota");

    // 2. Expired sub-key (expires_at_ms in the past) MUST return 401 invalid_api_key
    let (exp_id, exp_key) = create_subkey(&h, "Expired Key", 60, None, vec![]).await;
    sqlx::query("UPDATE virtual_keys SET expires_at_ms = 1000 WHERE id = ?")
        .bind(&exp_id)
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    let exp_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {exp_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Expired key probe"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(exp_resp.status(), StatusCode::UNAUTHORIZED);
    let exp_json: Value =
        serde_json::from_slice(&exp_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(exp_json["error"]["code"], "invalid_api_key");

    // 3. 8 concurrent /v1/chat/completions requests sharing one wallet + sub-key MUST settle
    //    serially via BEGIN IMMEDIATE with zero lost updates and monotonic ledger chain
    let (conc_id, conc_key) = create_subkey(&h, "Concurrent Billing Key", 500, None, vec![]).await;
    let balance_before: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();

    let mut tasks = Vec::new();
    for idx in 0..8_usize {
        let app_clone = h.app.clone();
        let key_clone = conc_key.clone();
        tasks.push(tokio::spawn(async move {
            let resp = app_clone
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/v1/chat/completions")
                        .header(header::AUTHORIZATION, format!("Bearer {key_clone}"))
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({
                                "model": "gpt-6.2-sol",
                                "stream": idx % 2 == 0,
                                "messages": [{"role": "user", "content": format!("Concurrent settlement #{idx}")}]
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            let _ = resp.into_body().collect().await.unwrap();
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }

    let balance_after: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();
    let key_used_after: i64 =
        sqlx::query_scalar("SELECT quota_used_nano_usd FROM virtual_keys WHERE id = ?")
            .bind(&conc_id)
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();
    let logs_sum: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(cost_nano_usd), 0) FROM usage_logs WHERE virtual_key_id = ?",
    )
    .bind(&conc_id)
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    let logs_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM usage_logs WHERE virtual_key_id = ?")
            .bind(&conc_id)
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();
    let ledger_rows = sqlx::query(
        "SELECT delta_nano_usd, balance_after_nano_usd FROM wallet_ledger
         WHERE user_id = ? AND kind = 'usage_charge'
         ORDER BY created_at_ms ASC, rowid ASC",
    )
    .bind(&demo_uid)
    .fetch_all(&h.state.db.reader)
    .await
    .unwrap();

    assert_eq!(logs_count, 8);
    assert!(logs_sum > 0);
    assert_eq!(balance_before - balance_after, logs_sum);
    assert_eq!(key_used_after, logs_sum);
    assert_eq!(ledger_rows.len(), 8);

    let mut running_bal = balance_before;
    for row in ledger_rows {
        let delta: i64 = row.get("delta_nano_usd");
        let after: i64 = row.get("balance_after_nano_usd");
        assert!(delta < 0);
        running_bal += delta;
        assert_eq!(after, running_bal);
    }
    assert_eq!(running_bal, balance_after);

    // 4. Upstream HTTP 302 Redirect pointing to internal target / 169.254.169.254 MUST NOT be followed
    let ssrf_target_hits = Arc::new(AtomicUsize::new(0));
    let ssrf_hits_clone = Arc::clone(&ssrf_target_hits);
    let ssrf_target_router = Router::new().route(
        "/secret",
        axum::routing::any(move || {
            let hits = Arc::clone(&ssrf_hits_clone);
            async move {
                hits.fetch_add(1, Ordering::SeqCst);
                (StatusCode::OK, "INTERNAL_METADATA_SECRET")
            }
        }),
    );
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let target_srv = tokio::spawn(async move {
        let _ = axum::serve(target_listener, ssrf_target_router).await;
    });

    let redirect_router = Router::new().route(
        "/v1/chat/completions",
        post(move || async move {
            (
                StatusCode::FOUND,
                [(header::LOCATION, format!("http://{target_addr}/secret"))],
                "Redirecting to internal target",
            )
        }),
    );
    let redirect_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect_addr = redirect_listener.local_addr().unwrap();
    let redirect_srv = tokio::spawn(async move {
        let _ = axum::serve(redirect_listener, redirect_router).await;
    });

    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let (st_redir_ch, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "302 Redirect Upstream",
            "baseUrl": format!("http://{redirect_addr}/v1"),
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-6.2-sol": "gpt-6.2-sol" },
            "initialKeys": [{ "label": "r1", "secret": "sk-redirect-probe-1234" }]
        })),
    )
    .await;
    assert_eq!(st_redir_ch, StatusCode::CREATED);

    let redir_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {conc_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "messages": [{"role": "user", "content": "Test 302 redirect block"}]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redir_resp.status(), StatusCode::BAD_GATEWAY);
    assert_eq!(
        ssrf_target_hits.load(Ordering::SeqCst),
        0,
        "reqwest::redirect::Policy::none() must NEVER follow 302 redirects"
    );

    redirect_srv.abort();
    target_srv.abort();
    h.state.db.shutdown().await.unwrap();
}
