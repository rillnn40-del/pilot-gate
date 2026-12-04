#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::features::channels::ensure_dev_channels_and_pricings;
use pilot_gate::shared::config::{AppConfig, CliArgs};
use pilot_gate::shared::db::DbPools;
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

struct Stage3Harness {
    state: AppState,
    app: Router,
    admin_cookie: String,
    admin_csrf: String,
    demo_id: String,
    demo_cookie: String,
    demo_csrf: String,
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
    let uid = body["session"]["userId"].as_str().unwrap().to_string();
    let csrf = body["session"]["csrfToken"].as_str().unwrap().to_string();
    (uid, cookie, csrf)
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

async fn spawn_stage3_harness(
    dir: &TempDir,
    label: &str,
    allow_private_upstream: bool,
) -> Stage3Harness {
    let db_path = dir.path().join(format!("{label}.db"));
    let db_url = format!(
        "sqlite://{}?mode=rwc",
        db_path.to_string_lossy().replace('\\', "/")
    );
    let args = CliArgs {
        dev: true,
        bind_addr: "127.0.0.1:8080".parse().unwrap(),
        database_url: db_url,
        admin_path: "/console".to_string(),
        master_key: None,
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

    let (_admin_id, admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;
    let (demo_id, demo_cookie, demo_csrf) =
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    Stage3Harness {
        state,
        app,
        admin_cookie,
        admin_csrf,
        demo_id,
        demo_cookie,
        demo_csrf,
    }
}

async fn create_subkey(
    h: &Stage3Harness,
    name: &str,
    rpm: u32,
    allowed_models: Vec<&str>,
) -> (String, String) {
    let (st, body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/keys",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({
            "name": name,
            "rpmLimit": rpm,
            "quotaLimitNanoUsd": null,
            "allowedModels": allowed_models,
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    (
        body["key"]["id"].as_str().unwrap().to_string(),
        body["plaintextKey"].as_str().unwrap().to_string(),
    )
}

#[tokio::test]
async fn data_plane_supports_x_api_key_cors_headers_and_strict_protocol_channel_isolation() {
    let dir = TempDir::new().unwrap();
    let h = spawn_stage3_harness(&dir, "s3_auth_cors_isolation", false).await;

    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    // Seed one OpenAI channel (gpt-5.4) and one Anthropic channel (claude-sonnet-4-6)
    let (st_oa, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "OpenAI Pool",
            "baseUrl": "mock://deterministic",
            "upstreamProtocol": "openai",
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-5.4": "gpt-5.4-upstream" },
            "initialKeys": [{ "label": "oa1", "secret": "sk-mock-oa-1111" }]
        })),
    )
    .await;
    assert_eq!(st_oa, StatusCode::CREATED);

    let (st_ant, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Anthropic Pool",
            "baseUrl": "mock://deterministic",
            "upstreamProtocol": "anthropic",
            "priority": 1,
            "weight": 100,
            "modelMap": { "claude-sonnet-4-6": "claude-sonnet-4-6-20260514" },
            "initialKeys": [{ "label": "ant1", "secret": "sk-mock-ant-2222" }]
        })),
    )
    .await;
    assert_eq!(st_ant, StatusCode::CREATED);

    let (_vk_id, raw_key) = create_subkey(&h, "Multi-Protocol Key", 60, vec![]).await;

    // 1. CORS preflight on /v1/messages permits x-api-key, anthropic-version, anthropic-beta
    let preflight = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::OPTIONS)
                .uri("/v1/messages")
                .header(header::ORIGIN, "https://claude-web.example")
                .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
                .header(
                    header::ACCESS_CONTROL_REQUEST_HEADERS,
                    "x-api-key,anthropic-version,anthropic-beta,content-type",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(preflight.status().is_success());
    let allowed_hdrs = preflight
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_HEADERS)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    assert!(allowed_hdrs.contains("x-api-key"));
    assert!(allowed_hdrs.contains("anthropic-version"));
    assert!(allowed_hdrs.contains("anthropic-beta"));

    // 2. GET /v1/models accepts x-api-key AND aggregates models from both healthy protocols
    let models_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/v1/models")
                .header("x-api-key", &raw_key)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(models_resp.status(), StatusCode::OK);
    let models_json: Value =
        serde_json::from_slice(&models_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let listed: Vec<&str> = models_json["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert!(listed.contains(&"gpt-5.4"));
    assert!(listed.contains(&"claude-sonnet-4-6"));

    // 3. Protocol isolation: /v1/chat/completions with claude-sonnet-4-6 (Anthropic-only) -> 502 OpenAI error;
    //    /v1/messages with gpt-5.4 (OpenAI-only) -> 502 Anthropic error!
    let cross_oa = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header("x-api-key", &raw_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "claude-sonnet-4-6",
                        "messages": [{ "role": "user", "content": "hi" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_oa.status(), StatusCode::BAD_GATEWAY);

    let cross_ant = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("x-api-key", &raw_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-5.4",
                        "max_tokens": 128,
                        "messages": [{ "role": "user", "content": "hi" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_ant.status(), StatusCode::BAD_GATEWAY);
    let cross_ant_json: Value =
        serde_json::from_slice(&cross_ant.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(cross_ant_json["type"], "error");
    assert_eq!(cross_ant_json["error"]["type"], "api_error");

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn openai_v1_responses_never_injects_stream_options_and_settles_stream_and_non_stream_with_cache()
 {
    // Real upstream server that strictly rejects `stream_options` (mirroring strict Responses API!)
    let upstream_app = Router::new().route(
        "/v1/responses",
        post(|body: bytes::Bytes| async move {
            let req: Value = serde_json::from_slice(&body).unwrap();
            if req.get("stream_options").is_some() {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({
                        "error": { "message": "Unknown parameter: 'stream_options'" }
                    })),
                )
                    .into_response();
            }
            let model = req["model"].as_str().unwrap_or("unknown").to_string();
            let is_stream = req["stream"].as_bool().unwrap_or(false);

            if !is_stream {
                axum::Json(json!({
                    "id": "resp_live_ns",
                    "object": "response",
                    "status": "completed",
                    "model": model,
                    "output": [{
                        "type": "message",
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": "Codex response ok." }]
                    }],
                    "usage": {
                        "input_tokens": 1_000,
                        "input_tokens_details": { "cached_tokens": 800 },
                        "output_tokens": 200,
                        "total_tokens": 1_200
                    }
                }))
                .into_response()
            } else {
                let sse = concat!(
                    "event: response.created\n",
                    "data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_live_st\",\"status\":\"in_progress\"}}\n\n",
                    "event: response.reasoning_summary_text.delta\n",
                    "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"Planning patch...\"}\n\n",
                    "event: response.output_text.delta\n",
                    "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Applied fix.\"}\n\n",
                    "event: response.completed\n",
                    "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_live_st\",\"status\":\"completed\",\"usage\":{\"input_tokens\":2000,\"input_tokens_details\":{\"cached_tokens\":1000},\"output_tokens\":300,\"total_tokens\":2300}}}\n\n"
                );
                (
                    StatusCode::OK,
                    [(header::CONTENT_TYPE, "text/event-stream")],
                    sse,
                )
                    .into_response()
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream_app).await;
    });

    let dir = TempDir::new().unwrap();
    let h = spawn_stage3_harness(&dir, "s3_openai_responses", true).await;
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
            "name": "Codex Responses Upstream",
            "baseUrl": format!("http://127.0.0.1:{port}/v1"),
            "upstreamProtocol": "openai",
            "injectIncludeUsage": true, // Even when true on channel, /v1/responses MUST NOT inject stream_options!
            "priority": 1,
            "weight": 100,
            "modelMap": { "gpt-5.4": "gpt-5.4-codex" },
            "initialKeys": [{ "label": "k1", "secret": "sk-codex-live-1111" }]
        })),
    )
    .await;
    assert_eq!(st_ch, StatusCode::CREATED);

    let (_vk_id, api_key) = create_subkey(&h, "Codex CLI Key", 60, vec!["gpt-5.4"]).await;
    let bal_before: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&h.demo_id)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();

    // 1. Non-stream POST /v1/responses
    //    gpt-5.4 pricing: input = $2.50/1M (2_500_000_000), cached = $0.625/1M (625_000_000), output = $10.00/1M (10_000_000_000)
    //    uncached = 200 * 2500 = 500_000; cached = 800 * 625 = 500_000; output = 200 * 10_000 = 2_000_000 => total = 3_000_000 nano-USD
    let ns_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/responses")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-5.4",
                        "instructions": "You are Codex.",
                        "input": "Fix main.rs"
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
    assert_eq!(ns_json["model"], "gpt-5.4-codex");

    // 2. Streaming POST /v1/responses (no [DONE], ends on response.completed)
    //    uncached = 1000 * 2500 = 2_500_000; cached = 1000 * 625 = 625_000; output = 300 * 10_000 = 3_000_000 => total = 6_125_000 nano-USD
    let st_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/responses")
                .header(header::AUTHORIZATION, format!("Bearer {api_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-5.4",
                        "stream": true,
                        "input": [{ "role": "user", "content": "Stream patch" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(st_resp.status(), StatusCode::OK);
    let st_text = String::from_utf8(
        st_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(st_text.contains("response.completed"));
    assert!(!st_text.contains("[DONE]"));

    let bal_after: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&h.demo_id)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();
    assert_eq!(bal_before - bal_after, 3_000_000 + 6_125_000);

    let last_log = sqlx::query(
        "SELECT prompt_tokens, cached_tokens, completion_tokens, cost_nano_usd, is_estimated_usage
         FROM usage_logs ORDER BY created_at_ms DESC, id DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(last_log.get::<i64, _>("prompt_tokens"), 2_000);
    assert_eq!(last_log.get::<i64, _>("cached_tokens"), 1_000);
    assert_eq!(last_log.get::<i64, _>("completion_tokens"), 300);
    assert_eq!(last_log.get::<i64, _>("cost_nano_usd"), 6_125_000);
    assert_eq!(last_log.get::<i64, _>("is_estimated_usage"), 0);

    srv.abort();
    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn anthropic_v1_messages_and_count_tokens_handle_caching_url_joining_midstream_drop_and_playground()
 {
    let beta_seen = Arc::new(AtomicUsize::new(0));
    let beta_seen_srv = Arc::clone(&beta_seen);

    let upstream_app = Router::new()
        // Root-style Anthropic base_url (`http://127.0.0.1:{port}`) -> gateway joins `/v1/messages`
        .route(
            "/v1/messages",
            post(move |headers: HeaderMap, body: bytes::Bytes| {
                let beta_counter = Arc::clone(&beta_seen_srv);
                async move {
                    let api_key = headers
                        .get("x-api-key")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let ver = headers
                        .get("anthropic-version")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    assert_eq!(api_key, "sk-ant-live-secret-7777");
                    assert_eq!(ver, "2023-06-01");
                    if headers
                        .get("anthropic-beta")
                        .and_then(|v| v.to_str().ok())
                        .is_some_and(|b| b.contains("interleaved-thinking"))
                    {
                        beta_counter.fetch_add(1, Ordering::SeqCst);
                    }

                    let req: Value = serde_json::from_slice(&body).unwrap();
                    let is_stream = req["stream"].as_bool().unwrap_or(false);
                    let model = req["model"].as_str().unwrap_or("claude").to_string();

                    if !is_stream {
                        axum::Json(json!({
                            "id": "msg_live_ns",
                            "type": "message",
                            "role": "assistant",
                            "model": model,
                            "content": [{ "type": "text", "text": "Claude non-stream reply." }],
                            "stop_reason": "end_turn",
                            "usage": {
                                "input_tokens": 200,
                                "cache_creation_input_tokens": 300,
                                "cache_read_input_tokens": 1_500,
                                "output_tokens": 100
                            }
                        }))
                        .into_response()
                    } else {
                        let sse = concat!(
                            "event: message_start\n",
                            "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_live_st\",\"type\":\"message\",\"role\":\"assistant\",\"usage\":{\"input_tokens\":200,\"cache_creation_input_tokens\":300,\"cache_read_input_tokens\":1500,\"output_tokens\":1}}}\n\n",
                            "event: content_block_delta\n",
                            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Inspecting repo...\"}}\n\n",
                            "event: content_block_delta\n",
                            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"text_delta\",\"text\":\"All checks green.\"}}\n\n",
                            "event: message_delta\n",
                            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":100}}\n\n",
                            "event: message_stop\n",
                            "data: {\"type\":\"message_stop\"}\n\n"
                        );
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            sse,
                        )
                            .into_response()
                    }
                }
            }),
        )
        // Relay-style base_url ALREADY ending in `/v1` (`http://127.0.0.1:{port}/relay/v1`)
        // -> gateway joins `/relay/v1/messages/count_tokens` without `/v1/v1`!
        // Returns 404 when model == "claude-3-7-sonnet" to test graceful token-estimate fallback!
        .route(
            "/relay/v1/messages/count_tokens",
            post(|body: bytes::Bytes| async move {
                let req: Value = serde_json::from_slice(&body).unwrap();
                if req["model"] == "claude-3-7-sonnet" {
                    return StatusCode::NOT_FOUND.into_response();
                }
                axum::Json(json!({ "input_tokens": 777 })).into_response()
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream_app).await;
    });

    let dir = TempDir::new().unwrap();
    let h = spawn_stage3_harness(&dir, "s3_anthropic_messages", true).await;
    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    // P1 Anthropic channel (root URL without /v1) for claude-sonnet-4-6
    let (st_ch1, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Anthropic Official Style",
            "baseUrl": format!("http://127.0.0.1:{port}"),
            "upstreamProtocol": "anthropic",
            "priority": 1,
            "weight": 100,
            "modelMap": { "claude-sonnet-4-6": "claude-sonnet-4-6-20260514" },
            "initialKeys": [{ "label": "a1", "secret": "sk-ant-live-secret-7777" }]
        })),
    )
    .await;
    assert_eq!(st_ch1, StatusCode::CREATED);

    // P1 Relay Anthropic channel (already ending in /v1) for count_tokens test on claude-3-7-sonnet & gpt-4o-mini alias
    let (st_ch2, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Anthropic Relay With V1",
            "baseUrl": format!("http://127.0.0.1:{port}/relay/v1"),
            "upstreamProtocol": "anthropic",
            "priority": 2,
            "weight": 100,
            "modelMap": {
                "claude-sonnet-4-6": "claude-sonnet-4-6",
                "claude-3-7-sonnet": "claude-3-7-sonnet"
            },
            "initialKeys": [{ "label": "a2", "secret": "sk-ant-relay-secret-8888" }]
        })),
    )
    .await;
    assert_eq!(st_ch2, StatusCode::CREATED);

    let (_vk_id, sub_key) = create_subkey(
        &h,
        "Claude Code Key",
        60,
        vec!["claude-sonnet-4-6", "claude-3-7-sonnet"],
    )
    .await;

    // 1. Anthropic standard error envelope on missing auth (401 authentication_error) and disallowed model (403 permission_error)
    let unauth_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);
    let unauth_json: Value =
        serde_json::from_slice(&unauth_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(unauth_json["type"], "error");
    assert_eq!(unauth_json["error"]["type"], "authentication_error");

    let forbid_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("x-api-key", &sub_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-5.4",
                        "max_tokens": 64,
                        "messages": [{ "role": "user", "content": "hi" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbid_resp.status(), StatusCode::FORBIDDEN);
    let forbid_json: Value =
        serde_json::from_slice(&forbid_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(forbid_json["error"]["type"], "permission_error");

    // 2. Non-stream & Stream POST /v1/messages exact Prompt Caching billing math:
    //    claude-sonnet-4-6: input=$3.00/1M (3_000_000_000), cached=$0.30/1M (300_000_000), output=$15.00/1M (15_000_000_000)
    //    prompt_tokens = 200 + 300 + 1500 = 2000; cached_tokens = 1500; uncached = 500
    //    cost = (500 * 3000 + 1500 * 300) + (100 * 15000) = 1_950_000 + 1_500_000 = 3_450_000 nano-USD each!
    let bal_before: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&h.demo_id)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();

    for is_stream in [false, true] {
        let resp = h
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/messages")
                    .header("x-api-key", &sub_key)
                    .header("anthropic-beta", "interleaved-thinking-2025-05-14")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "model": "claude-sonnet-4-6",
                            "max_tokens": 1024,
                            "stream": is_stream,
                            "system": "You are Claude Code.",
                            "messages": [{ "role": "user", "content": "Audit repository" }]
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
    assert_eq!(beta_seen.load(Ordering::SeqCst), 2);

    let bal_after: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&h.demo_id)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();
    assert_eq!(bal_before - bal_after, 3_450_000 * 2);

    let ant_log = sqlx::query(
        "SELECT prompt_tokens, cached_tokens, completion_tokens, cost_nano_usd, is_estimated_usage
         FROM usage_logs ORDER BY created_at_ms DESC, id DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(ant_log.get::<i64, _>("prompt_tokens"), 2_000);
    assert_eq!(ant_log.get::<i64, _>("cached_tokens"), 1_500);
    assert_eq!(ant_log.get::<i64, _>("completion_tokens"), 100);
    assert_eq!(ant_log.get::<i64, _>("cost_nano_usd"), 3_450_000);
    assert_eq!(ant_log.get::<i64, _>("is_estimated_usage"), 0);

    // 3. POST /v1/messages/count_tokens: 404 fallback on P1 -> P2 relay returns 777 on claude-sonnet-4-6;
    //    and when relay ALSO returns 404 on claude-3-7-sonnet, gracefully falls back to 200 OK estimated input_tokens with ZERO wallet charge!
    let ct_exact = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("x-api-key", &sub_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "claude-sonnet-4-6",
                        "messages": [{ "role": "user", "content": "Count my tokens please" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ct_exact.status(), StatusCode::OK);
    let ct_exact_json: Value =
        serde_json::from_slice(&ct_exact.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(ct_exact_json["input_tokens"], 777);

    let ct_fallback = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages/count_tokens")
                .header("x-api-key", &sub_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "claude-3-7-sonnet",
                        "messages": [{ "role": "user", "content": "Fallback when relay returns 404" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ct_fallback.status(), StatusCode::OK);
    let ct_fb_json: Value =
        serde_json::from_slice(&ct_fallback.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert!(ct_fb_json["input_tokens"].as_u64().unwrap() >= 1);

    let bal_after_ct: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&h.demo_id)
        .fetch_one(&h.state.db.reader)
        .await
        .unwrap();
    assert_eq!(
        bal_after_ct, bal_after,
        "count_tokens must incur zero wallet deduction"
    );

    // 4. Mid-stream disconnect on Anthropic `mock://drop-midstream` preserves message_start exact cached/input tokens
    //    and Playground seamlessly streams against an Anthropic-only mock channel!
    sqlx::query("DELETE FROM channels")
        .execute(&h.state.db.writer)
        .await
        .unwrap();
    let (st_mock_ant, mock_ant_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Anthropic Mock Drop",
            "baseUrl": "mock://drop-midstream?prompt_tokens=600&cached_tokens=400",
            "upstreamProtocol": "anthropic",
            "priority": 1,
            "weight": 100,
            "modelMap": { "claude-sonnet-4-6": "claude-sonnet-4-6" },
            "initialKeys": [{ "label": "m1", "secret": "sk-ant-mock-1111" }]
        })),
    )
    .await;
    assert_eq!(st_mock_ant, StatusCode::CREATED);
    let mock_ant_id = mock_ant_body["channel"]["id"].as_str().unwrap().to_string();

    let drop_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/messages")
                .header("x-api-key", &sub_key)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "claude-sonnet-4-6",
                        "max_tokens": 512,
                        "stream": true,
                        "messages": [{ "role": "user", "content": "Trigger midstream drop" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(drop_resp.status(), StatusCode::OK);
    let _ = drop_resp.into_body().collect().await.unwrap();

    let drop_log = sqlx::query(
        "SELECT prompt_tokens, cached_tokens, completion_tokens, is_estimated_usage, error_code
         FROM usage_logs ORDER BY created_at_ms DESC, id DESC LIMIT 1",
    )
    .fetch_one(&h.state.db.reader)
    .await
    .unwrap();
    assert_eq!(drop_log.get::<i64, _>("prompt_tokens"), 600);
    assert_eq!(drop_log.get::<i64, _>("cached_tokens"), 400);
    assert!(drop_log.get::<i64, _>("completion_tokens") > 0);
    assert_eq!(drop_log.get::<i64, _>("is_estimated_usage"), 1);
    assert_eq!(
        drop_log.get::<Option<String>, _>("error_code").as_deref(),
        Some("UPSTREAM_STREAM_INTERRUPTED")
    );

    // Clear cooldown & switch Anthropic channel to mock://reasoning for Playground dual-protocol verification!
    sqlx::query(
        "UPDATE channels SET base_url = 'mock://reasoning' WHERE id = ?;
         UPDATE channel_keys SET cooldown_until_ms = NULL, consecutive_failures = 0;",
    )
    .bind(&mock_ant_id)
    .execute(&h.state.db.writer)
    .await
    .unwrap();

    let pg_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/playground/completions")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::COOKIE, &h.demo_cookie)
                .header("x-csrf-token", &h.demo_csrf)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "rawApiKey": sub_key,
                        "model": "claude-sonnet-4-6",
                        "stream": true,
                        "messages": [
                            { "role": "system", "content": "Be concise." },
                            { "role": "user", "content": "Hello Anthropic Playground!" }
                        ]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(pg_resp.status(), StatusCode::OK);
    let pg_sse = String::from_utf8(
        pg_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(pg_sse.contains("event: meta"));
    assert!(pg_sse.contains("event: delta"));
    assert!(pg_sse.contains("event: done"));

    srv.abort();
    h.state.db.shutdown().await.unwrap();
}
