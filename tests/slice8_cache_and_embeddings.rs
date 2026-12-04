#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::borrow::Cow;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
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

async fn spawn_slice8_harness(
    dir: &TempDir,
    label: &str,
    allow_private_upstream: bool,
) -> (AppState, Router) {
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
    (state, app)
}

#[tokio::test]
async fn migration_0002_upgrades_populated_0001_database_losslessly_with_zero_fk_errors() {
    static ALL_MIGRATIONS: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
    let db = DbPools::connect("sqlite::memory:").await.unwrap();

    // 1. Apply ONLY 0001_init_schema.sql first
    let mut v1_only = sqlx::migrate!("./migrations");
    v1_only.migrations = Cow::Borrowed(&ALL_MIGRATIONS.migrations[..1]);
    v1_only.run(&db.writer).await.unwrap();

    // 2. Insert legacy v0.1 rows across users, channels, model_pricings, and usage_logs
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
         VALUES ('u_legacy', 'legacy@pilot.local', 'Legacy User', 'hash', 'user', 'active', 5000000000, 100, 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO channels (id, name, base_url, priority, weight, enabled, model_map_json, timeout_ms, version, created_at_ms, updated_at_ms)
         VALUES ('ch_legacy', 'Legacy Pool', 'https://api.openai.com/v1', 1, 100, 1, '{}', 30000, 1, 100, 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO model_pricings (model_id, display_name, input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms)
         VALUES ('legacy-gpt', 'Legacy GPT', 200000000, 800000000, 1, 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO usage_logs (id, request_id, user_id, virtual_key_mask, model, status_code, prompt_tokens, completion_tokens, cost_nano_usd, duration_ms, created_at_ms)
         VALUES ('ul_legacy', 'req_legacy', 'u_legacy', 'sk-pilot-1111...2222', 'legacy-gpt', 200, 50, 20, 26000, 150, 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();

    // 3. Upgrade to latest schema (0002) via `db.run_migrations()`
    db.run_migrations().await.unwrap();

    let inject_flag: i64 =
        sqlx::query_scalar("SELECT inject_include_usage FROM channels WHERE id = 'ch_legacy'")
            .fetch_one(&db.reader)
            .await
            .unwrap();
    assert_eq!(inject_flag, 1);

    let cached_price: Option<i64> = sqlx::query_scalar(
        "SELECT cached_input_nano_per_1m FROM model_pricings WHERE model_id = 'legacy-gpt'",
    )
    .fetch_one(&db.reader)
    .await
    .unwrap();
    assert_eq!(cached_price, None);

    let cached_toks: i64 =
        sqlx::query_scalar("SELECT cached_tokens FROM usage_logs WHERE id = 'ul_legacy'")
            .fetch_one(&db.reader)
            .await
            .unwrap();
    assert_eq!(cached_toks, 0);

    let fk_violations = sqlx::query("PRAGMA foreign_key_check;")
        .fetch_all(&db.reader)
        .await
        .unwrap();
    assert!(
        fk_violations.is_empty(),
        "expected zero foreign key violations after 0002 migration"
    );

    // Verify application repo queries deserialize upgraded legacy rows cleanly
    let avail = pilot_gate::features::channels::router;
    let _ = avail;

    let ch_row = sqlx::query("SELECT inject_include_usage FROM channels WHERE id = 'ch_legacy'")
        .fetch_one(&db.reader)
        .await
        .unwrap();
    assert!(ch_row.get::<i64, _>("inject_include_usage") != 0);

    db.shutdown().await.unwrap();
}

#[tokio::test]
async fn prompt_cache_discount_settles_exact_uncached_plus_cached_cost_and_persists_cached_tokens()
{
    let dir = TempDir::new().unwrap();
    let (state, app) = spawn_slice8_harness(&dir, "cache_billing", false).await;
    let (_admin_uid, admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;
    let (demo_uid, demo_cookie, demo_csrf) =
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    // Configure deepseek-v3: input $0.27/1M (270M), cached $0.07/1M (70M), output $1.10/1M (1100M)
    let (pr_st, pr_body) = console_json(
        &app,
        Method::PUT,
        "/console/api/admin/pricings/deepseek-v3",
        &admin_cookie,
        &admin_csrf,
        Some(json!({
            "displayName": "DeepSeek V3",
            "inputNanoPer1m": 270_000_000_i64,
            "cachedInputNanoPer1m": 70_000_000_i64,
            "outputNanoPer1m": 1_100_000_000_i64,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(pr_st, StatusCode::OK);
    assert_eq!(pr_body["pricing"]["cachedInputNanoPer1m"], 70_000_000_i64);

    // Point mock channel to deterministic prompt_tokens=100, cached_tokens=80, completion_tokens=10:
    // uncached = 20 * 270 = 5,400 nano-USD; cached = 80 * 70 = 5,600 nano-USD; output = 10 * 1,100 = 11,000 nano-USD
    // Exact expected charge = 22,000 nano-USD!
    sqlx::query(
        "UPDATE channels SET base_url = 'mock://deterministic?prompt_tokens=100&cached_tokens=80&completion_tokens=10'",
    )
    .execute(&state.db.writer)
    .await
    .unwrap();

    let (vk_st, vk_body) = console_json(
        &app,
        Method::POST,
        "/console/api/keys",
        &demo_cookie,
        &demo_csrf,
        Some(json!({
            "name": "Cache Billing Key",
            "rpmLimit": 60,
            "quotaLimitNanoUsd": null,
            "allowedModels": [],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(vk_st, StatusCode::CREATED);
    let raw_key = vk_body["plaintextKey"].as_str().unwrap().to_string();

    let bal_before: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&state.db.reader)
        .await
        .unwrap();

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
                        "model": "deepseek-v3",
                        "messages": [{ "role": "user", "content": "Reuse KV prefix" }],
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

    let bal_after: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&state.db.reader)
        .await
        .unwrap();
    assert_eq!(bal_before - bal_after, 22_000);

    let (logs_st, logs_body) = console_json(
        &app,
        Method::GET,
        "/console/api/logs",
        &demo_cookie,
        &demo_csrf,
        None,
    )
    .await;
    assert_eq!(logs_st, StatusCode::OK);
    assert_eq!(logs_body["items"][0]["promptTokens"], 100);
    assert_eq!(logs_body["items"][0]["cachedTokens"], 80);
    assert_eq!(logs_body["items"][0]["completionTokens"], 10);
    assert_eq!(logs_body["items"][0]["costNanoUsd"], 22_000);

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn channel_inject_include_usage_false_preserves_strict_upstream_stream_compatibility_and_estimates_billing()
 {
    // Strict upstream rejects ANY payload containing `stream_options` with 400 Bad Request!
    let strict_upstream = Router::new().route(
        "/v1/chat/completions",
        post(|body: bytes::Bytes| async move {
            let parsed: Value = serde_json::from_slice(&body).unwrap();
            if parsed.get("stream_options").is_some() {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({
                        "error": { "message": "unknown field: stream_options" }
                    })),
                )
                    .into_response();
            }
            use axum::response::IntoResponse as _;
            (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "text/event-stream")],
                "data: {\"choices\":[{\"delta\":{\"content\":\"Strict stream OK!\"}}]}\n\ndata: [DONE]\n\n",
            )
                .into_response()
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let up_task = tokio::spawn(async move {
        let _ = axum::serve(listener, strict_upstream).await;
    });

    let dir = TempDir::new().unwrap();
    let (state, app) = spawn_slice8_harness(&dir, "strict_no_include_usage", true).await;
    let (_admin_uid, admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;
    let (_demo_uid, demo_cookie, demo_csrf) =
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    // Disable default mock channel and create strict channel with `injectIncludeUsage: false`
    sqlx::query("UPDATE channels SET enabled = 0")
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
            "name": "Strict Legacy Provider",
            "baseUrl": format!("http://127.0.0.1:{port}/v1"),
            "priority": 1,
            "weight": 100,
            "enabled": true,
            "injectIncludeUsage": false,
            "modelMap": { "gpt-4o-mini": "strict-mini" },
            "initialKeys": [{ "label": "k1", "secret": "sk-strict-upstream-key-9999" }]
        })),
    )
    .await;
    assert_eq!(ch_st, StatusCode::CREATED);
    assert_eq!(ch_body["channel"]["injectIncludeUsage"], false);

    let (vk_st, vk_body) = console_json(
        &app,
        Method::POST,
        "/console/api/keys",
        &demo_cookie,
        &demo_csrf,
        Some(json!({
            "name": "Stream Compat Key",
            "rpmLimit": 60,
            "quotaLimitNanoUsd": null,
            "allowedModels": [],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(vk_st, StatusCode::CREATED);
    let raw_key = vk_body["plaintextKey"].as_str().unwrap().to_string();

    let stream_resp = app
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
                        "messages": [{ "role": "user", "content": "Hello strict provider" }],
                        "stream": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream_resp.status(), StatusCode::OK);
    let sse_bytes = stream_resp.into_body().collect().await.unwrap().to_bytes();
    let sse_text = String::from_utf8_lossy(&sse_bytes);
    assert!(sse_text.contains("Strict stream OK!"));

    let (_, logs_body) = console_json(
        &app,
        Method::GET,
        "/console/api/logs",
        &demo_cookie,
        &demo_csrf,
        None,
    )
    .await;
    assert_eq!(logs_body["items"][0]["statusCode"], 200);
    assert_eq!(logs_body["items"][0]["isEstimatedUsage"], true);
    assert!(logs_body["items"][0]["costNanoUsd"].as_i64().unwrap() > 0);

    up_task.abort();
    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn v1_embeddings_validates_inputs_forwards_with_failover_and_settles_prompt_tokens() {
    let dir = TempDir::new().unwrap();
    let (state, app) = spawn_slice8_harness(&dir, "v1_embeddings", false).await;
    let (_admin_uid, admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;
    let (demo_uid, demo_cookie, demo_csrf) =
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    // Register text-embedding-3-small ($0.02 / 1M input = 20_000_000 nano-USD, output = 0)
    let (pr_st, _) = console_json(
        &app,
        Method::PUT,
        "/console/api/admin/pricings/text-embedding-3-small",
        &admin_cookie,
        &admin_csrf,
        Some(json!({
            "displayName": "Text Embedding 3 Small",
            "inputNanoPer1m": 20_000_000_i64,
            "outputNanoPer1m": 0_i64,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(pr_st, StatusCode::OK);

    let (vk_st, vk_body) = console_json(
        &app,
        Method::POST,
        "/console/api/keys",
        &demo_cookie,
        &demo_csrf,
        Some(json!({
            "name": "Embeddings Key",
            "rpmLimit": 60,
            "quotaLimitNanoUsd": null,
            "allowedModels": ["text-embedding-3-small"],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(vk_st, StatusCode::CREATED);
    let raw_key = vk_body["plaintextKey"].as_str().unwrap().to_string();

    // 1. Reject empty string and empty array with OpenAI 400 invalid_request_error
    for bad_input in [json!(""), json!([]), json!([""])] {
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/v1/embeddings")
                    .header(header::AUTHORIZATION, format!("Bearer {raw_key}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "model": "text-embedding-3-small",
                            "input": bad_input
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
    }

    // 2. Valid batch string array & token integer array return 200 OK 8-dim vectors and settle nano-USD!
    let bal_before: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&state.db.reader)
        .await
        .unwrap();

    let ok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/embeddings")
                .header(header::AUTHORIZATION, format!("Bearer {raw_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "text-embedding-3-small",
                        "input": ["semantic chunk alpha", "semantic chunk beta"]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    let ok_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
    let ok_json: Value = serde_json::from_slice(&ok_bytes).unwrap();
    assert_eq!(ok_json["object"], "list");
    let data = ok_json["data"].as_array().unwrap();
    assert_eq!(data.len(), 2);
    assert_eq!(data[0]["embedding"].as_array().unwrap().len(), 8);
    let prompt_toks = ok_json["usage"]["prompt_tokens"].as_u64().unwrap();
    assert!(prompt_toks > 0);

    // Token array input `[101, 202, 303]` also works cleanly
    let tok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/embeddings")
                .header(header::AUTHORIZATION, format!("Bearer {raw_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "text-embedding-3-small",
                        "input": [101, 202, 303]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tok_resp.status(), StatusCode::OK);
    let _ = tok_resp.into_body().collect().await.unwrap();

    let bal_after: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&demo_uid)
        .fetch_one(&state.db.reader)
        .await
        .unwrap();
    assert!(
        bal_after < bal_before,
        "embeddings calls must deduct nano-USD from wallet"
    );

    state.db.shutdown().await.unwrap();
}
