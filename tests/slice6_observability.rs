#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use futures_util::StreamExt;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::features::channels::ensure_dev_channels_and_pricings;
use pilot_gate::shared::config::{AppConfig, CliArgs};
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::error::now_ms;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

struct TestHarness {
    state: AppState,
    app: Router,
    admin_id: String,
    admin_cookie: String,
    admin_csrf: String,
    demo_id: String,
    demo_cookie: String,
    demo_csrf: String,
}

async fn spawn_harness(dir: &TempDir, db_label: &str) -> TestHarness {
    let db_path = dir.path().join(format!("{db_label}.db"));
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
        allow_private_upstream: false,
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

    let (admin_id, admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;
    let (demo_id, demo_cookie, demo_csrf) =
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    TestHarness {
        state,
        app,
        admin_id,
        admin_cookie,
        admin_csrf,
        demo_id,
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

async fn register_second_tenant(
    h: &TestHarness,
    email: &str,
    grant_nano_usd: i64,
) -> (String, String, String) {
    let (inv_status, inv_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/admin/codes/invites",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({ "count": 1, "note": "slice6 tenant2" })),
    )
    .await;
    assert_eq!(inv_status, StatusCode::CREATED);
    let code = inv_body["codes"][0]["code"].as_str().unwrap().to_string();

    let reg_resp = h
        .app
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
                        "email": email,
                        "displayName": "Tenant Two",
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
    let uid = body["session"]["userId"].as_str().unwrap().to_string();
    let csrf = body["session"]["csrfToken"].as_str().unwrap().to_string();

    if grant_nano_usd > 0 {
        let (adj_status, _) = console_json(
            &h.app,
            Method::POST,
            &format!("/console/api/admin/tenants/users/{uid}/adjust-balance"),
            &h.admin_cookie,
            &h.admin_csrf,
            Some(json!({
                "deltaNanoUsd": grant_nano_usd,
                "note": "slice6 test balance"
            })),
        )
        .await;
        assert_eq!(adj_status, StatusCode::OK);
    }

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

async fn create_subkey_for(
    app: &Router,
    cookie: &str,
    csrf: &str,
    name: &str,
    rpm_limit: u32,
    quota_limit_nano_usd: Option<i64>,
    allowed_models: Vec<&str>,
) -> (String, String) {
    let (status, body) = console_json(
        app,
        Method::POST,
        "/console/api/keys",
        cookie,
        csrf,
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSseFrame {
    event: String,
    data: String,
}

fn parse_sse_blocks(raw: &str) -> (Vec<ParsedSseFrame>, Vec<String>, String) {
    let normalized = raw.replace("\r\n", "\n");
    let mut blocks: Vec<&str> = normalized.split("\n\n").collect();
    let remainder = blocks.pop().unwrap_or("").to_string();

    let mut events = Vec::new();
    let mut comments = Vec::new();

    for block in blocks {
        let lines: Vec<&str> = block.lines().filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        let mut ev_name = "message".to_string();
        let mut data_lines = Vec::new();
        let mut has_data_or_ev = false;

        for line in lines {
            if let Some(rest) = line.strip_prefix(':') {
                comments.push(rest.trim().to_string());
            } else if let Some(rest) = line.strip_prefix("event:") {
                has_data_or_ev = true;
                ev_name = rest.trim().to_string();
            } else if let Some(rest) = line.strip_prefix("data:") {
                has_data_or_ev = true;
                let clean = rest.strip_prefix(' ').unwrap_or(rest);
                data_lines.push(clean.to_string());
            }
        }

        if has_data_or_ev {
            events.push(ParsedSseFrame {
                event: ev_name,
                data: data_lines.join("\n"),
            });
        }
    }

    (events, comments, remainder)
}

struct SeedLogRow<'a> {
    id: &'a str,
    request_id: &'a str,
    user_id: &'a str,
    key_mask: &'a str,
    model: &'a str,
    status_code: i64,
    cost_nano_usd: i64,
    created_at_ms: i64,
}

async fn insert_log_row(db: &DbPools, row: SeedLogRow<'_>) {
    sqlx::query(
        "INSERT INTO usage_logs (
            id, request_id, user_id, virtual_key_id, virtual_key_mask,
            channel_id, channel_name, model, is_stream, status_code, error_code,
            prompt_tokens, completion_tokens, is_estimated_usage, cost_nano_usd,
            ttft_ms, duration_ms, failover_attempts, created_at_ms
        ) VALUES (?, ?, ?, NULL, ?, 'ch_1', 'Primary Mock', ?, 1, ?, ?, 12, 34, 0, ?, 45, 180, 0, ?)",
    )
    .bind(row.id)
    .bind(row.request_id)
    .bind(row.user_id)
    .bind(row.key_mask)
    .bind(row.model)
    .bind(row.status_code)
    .bind(if row.status_code >= 400 {
        Some("UPSTREAM_ERROR")
    } else {
        None
    })
    .bind(row.cost_nano_usd)
    .bind(row.created_at_ms)
    .execute(&db.writer)
    .await
    .unwrap();
}

#[tokio::test]
async fn logs_keyset_cursor_paginates_across_same_millisecond_without_duplicates_or_skips() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "slice6_keyset").await;

    // Unauthenticated request returns 401 SESSION_EXPIRED
    let unauth_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console/api/logs")
                .header(header::HOST, "127.0.0.1:8080")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // Insert 7 rows: 4 share identical created_at_ms = 1_760_000_000_500
    let rows = [
        ("ulg_07", "req_07", 1_760_000_000_600_i64),
        ("ulg_06", "req_06", 1_760_000_000_500_i64),
        ("ulg_05", "req_05", 1_760_000_000_500_i64),
        ("ulg_04", "req_04", 1_760_000_000_500_i64),
        ("ulg_03", "req_03", 1_760_000_000_500_i64),
        ("ulg_02", "req_02", 1_760_000_000_400_i64),
        ("ulg_01", "req_01", 1_760_000_000_300_i64),
    ];
    for (id, req_id, ts) in rows {
        insert_log_row(
            &h.state.db,
            SeedLogRow {
                id,
                request_id: req_id,
                user_id: &h.demo_id,
                key_mask: "sk-pilot-aaaa...1111",
                model: "gpt-6.2-sol",
                status_code: 200,
                cost_nano_usd: 2500,
                created_at_ms: ts,
            },
        )
        .await;
    }

    let mut collected_ids = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;

    loop {
        let uri = match &cursor {
            Some(c) => format!("/console/api/logs?limit=2&cursor={c}"),
            None => "/console/api/logs?limit=2".to_string(),
        };
        let (status, body) = console_json(
            &h.app,
            Method::GET,
            &uri,
            &h.demo_cookie,
            &h.demo_csrf,
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["serverNowMs"].as_i64().unwrap() > 1_700_000_000_000);

        let items = body["items"].as_array().unwrap();
        assert!(!items.is_empty());
        assert!(items.len() <= 2);

        for item in items {
            // Verify exact camelCase UsageLogDto contract and zero prompt/completion columns
            assert!(item.get("requestId").is_some());
            assert!(item.get("virtualKeyMask").is_some());
            assert!(item.get("promptTokens").is_some());
            assert!(item.get("completionTokens").is_some());
            assert!(item.get("isEstimatedUsage").is_some());
            assert!(item.get("costNanoUsd").is_some());
            assert!(item.get("failoverAttempts").is_some());
            assert!(item.get("prompt").is_none());
            assert!(item.get("completion").is_none());
            assert!(item.get("messages").is_none());
            collected_ids.push(item["id"].as_str().unwrap().to_string());
        }

        pages += 1;
        assert!(pages <= 10, "pagination loop did not terminate");
        cursor = body["nextCursor"].as_str().map(ToString::to_string);
        if cursor.is_none() {
            break;
        }
    }

    assert_eq!(pages, 4);
    assert_eq!(
        collected_ids,
        vec![
            "ulg_07", "ulg_06", "ulg_05", "ulg_04", "ulg_03", "ulg_02", "ulg_01"
        ]
    );

    // Limit clamping: limit=0 -> 1 item
    let (clamp_status, clamp_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?limit=0",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(clamp_status, StatusCode::OK);
    assert_eq!(clamp_body["items"].as_array().unwrap().len(), 1);
    assert_eq!(clamp_body["nextCursor"], "1760000000600:ulg_07");

    // Malformed cursors return 400 VALIDATION_FAILED
    for bad_cursor in ["not-a-cursor", "abc:ulg_05", "1760000000500:", ":ulg_05"] {
        let (bad_status, bad_body) = console_json(
            &h.app,
            Method::GET,
            &format!("/console/api/logs?cursor={bad_cursor}"),
            &h.demo_cookie,
            &h.demo_csrf,
            None,
        )
        .await;
        assert_eq!(bad_status, StatusCode::BAD_REQUEST);
        assert_eq!(bad_body["error"]["code"], "VALIDATION_FAILED");
    }

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn logs_enforces_tenant_isolation_and_escapes_like_wildcards_safely() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "slice6_isolation_filters").await;
    let (tenant2_id, _t2_cookie, _t2_csrf) =
        register_second_tenant(&h, "tenant2@pilot.local", 0).await;

    insert_log_row(
        &h.state.db,
        SeedLogRow {
            id: "ulg_demo_ok",
            request_id: "req_special_99%abc",
            user_id: &h.demo_id,
            key_mask: "sk-pilot-ab_cd...1111",
            model: "gpt_4o_100%",
            status_code: 200,
            cost_nano_usd: 1200,
            created_at_ms: 1_760_000_001_000,
        },
    )
    .await;
    insert_log_row(
        &h.state.db,
        SeedLogRow {
            id: "ulg_demo_err",
            request_id: "req_special_999abc",
            user_id: &h.demo_id,
            key_mask: "sk-pilot-abXcd...2222",
            model: "gptX4oX1000",
            status_code: 502,
            cost_nano_usd: 0,
            created_at_ms: 1_760_000_002_000,
        },
    )
    .await;
    insert_log_row(
        &h.state.db,
        SeedLogRow {
            id: "ulg_tenant2_secret",
            request_id: "req_tenant2_only",
            user_id: &tenant2_id,
            key_mask: "sk-pilot-9999...9999",
            model: "deepseek-v3",
            status_code: 200,
            cost_nano_usd: 8800,
            created_at_ms: 1_760_000_003_000,
        },
    )
    .await;
    insert_log_row(
        &h.state.db,
        SeedLogRow {
            id: "ulg_admin_own",
            request_id: "req_admin_only",
            user_id: &h.admin_id,
            key_mask: "sk-pilot-0000...0000",
            model: "gpt-6.2-sol",
            status_code: 200,
            cost_nano_usd: 3300,
            created_at_ms: 1_760_000_004_000,
        },
    )
    .await;

    // 1. Non-admin passing `scope=all` MUST still be forced to `user_id = demo_id`
    let (demo_all_status, demo_all_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?scope=all",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(demo_all_status, StatusCode::OK);
    let demo_items = demo_all_body["items"].as_array().unwrap();
    assert_eq!(demo_items.len(), 2);
    assert!(demo_items.iter().all(|it| it["userId"] == h.demo_id));

    // 2. Admin default (`scope` omitted or `scope=mine`) sees only admin's own logs
    let (_, admin_mine_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs",
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    let admin_mine_items = admin_mine_body["items"].as_array().unwrap();
    assert_eq!(admin_mine_items.len(), 1);
    assert_eq!(admin_mine_items[0]["id"], "ulg_admin_own");

    // 3. Admin with `scope=all` sees all 4 logs across tenants
    let (_, admin_all_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?scope=all",
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(admin_all_body["items"].as_array().unwrap().len(), 4);

    // 4. Status filters (`ok` < 400, `error` >= 400)
    let (_, ok_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?status=ok",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(ok_body["items"].as_array().unwrap().len(), 1);
    assert_eq!(ok_body["items"][0]["id"], "ulg_demo_ok");

    let (_, err_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?status=error",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(err_body["items"].as_array().unwrap().len(), 1);
    assert_eq!(err_body["items"][0]["id"], "ulg_demo_err");

    // 5. LIKE wildcard escaping: `%` and `_` must match literally, not as wildcards!
    let (_, pct_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?q=REQ_SPECIAL_99%25",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    let pct_items = pct_body["items"].as_array().unwrap();
    assert_eq!(pct_items.len(), 1);
    assert_eq!(pct_items[0]["id"], "ulg_demo_ok");

    let (_, underscore_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?q=ab_cd",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    let us_items = underscore_body["items"].as_array().unwrap();
    assert_eq!(us_items.len(), 1);
    assert_eq!(us_items[0]["id"], "ulg_demo_ok");

    // 6. Exact model filter
    let (_, model_body) = console_json(
        &h.app,
        Method::GET,
        "/console/api/logs?model=gptX4oX1000",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    let model_items = model_body["items"].as_array().unwrap();
    assert_eq!(model_items.len(), 1);
    assert_eq!(model_items[0]["id"], "ulg_demo_err");

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn playground_completions_streams_four_frames_settles_billing_and_blocks_cross_tenant_keys() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "slice6_playground").await;

    let (demo_key_id, demo_raw_key) = create_subkey_for(
        &h.app,
        &h.demo_cookie,
        &h.demo_csrf,
        "Demo PG Key",
        60,
        None,
        vec!["deepseek-v4-pro"],
    )
    .await;

    let (_t2_id, t2_cookie, t2_csrf) =
        register_second_tenant(&h, "other@pilot.local", 5_000_000_000).await;
    let (other_key_id, other_raw_key) = create_subkey_for(
        &h.app,
        &t2_cookie,
        &t2_csrf,
        "Other Tenant Key",
        60,
        None,
        vec!["deepseek-v4-pro"],
    )
    .await;

    // 1. Missing X-CSRF-Token -> 403 CSRF_TOKEN_INVALID
    let no_csrf_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/playground/completions")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::COOKIE, &h.demo_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "virtualKeyId": demo_key_id,
                        "model": "deepseek-v4-pro",
                        "messages": [{ "role": "user", "content": "Hello" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_csrf_resp.status(), StatusCode::FORBIDDEN);

    // 2. Missing both virtualKeyId and rawApiKey -> 400 VALIDATION_FAILED
    let (missing_cred_status, missing_cred_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/playground/completions",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({
            "model": "deepseek-v4-pro",
            "messages": [{ "role": "user", "content": "Hello" }]
        })),
    )
    .await;
    assert_eq!(missing_cred_status, StatusCode::BAD_REQUEST);
    assert_eq!(missing_cred_body["error"]["code"], "VALIDATION_FAILED");

    // 3. Cross-tenant rawApiKey theft attempt -> 403 FORBIDDEN!
    let (cross_raw_status, cross_raw_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/playground/completions",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({
            "rawApiKey": other_raw_key,
            "model": "deepseek-v4-pro",
            "messages": [{ "role": "user", "content": "Try using someone else's key" }]
        })),
    )
    .await;
    assert_eq!(cross_raw_status, StatusCode::FORBIDDEN);
    assert_eq!(cross_raw_body["error"]["code"], "FORBIDDEN");

    // 4. Cross-tenant virtualKeyId attempt -> 404 NOT_FOUND (or 403 FORBIDDEN)
    let (cross_id_status, _) = console_json(
        &h.app,
        Method::POST,
        "/console/api/playground/completions",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({
            "virtualKeyId": other_key_id,
            "model": "deepseek-v4-pro",
            "messages": [{ "role": "user", "content": "Try using someone else's key ID" }]
        })),
    )
    .await;
    assert!(matches!(
        cross_id_status,
        StatusCode::NOT_FOUND | StatusCode::FORBIDDEN
    ));

    // 5. Happy-path SSE stream via virtualKeyId: meta -> delta (reasoning + content) -> done
    let initial_balance: i64 =
        sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
            .bind(&h.demo_id)
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();

    let sse_resp = h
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
                        "virtualKeyId": demo_key_id,
                        "model": "deepseek-v4-pro",
                        "messages": [
                            { "role": "system", "content": "Be concise." },
                            { "role": "user", "content": "SECRET_USER_PROMPT_DO_NOT_LOG_98765" }
                        ],
                        "maxTokens": 128,
                        "temperature": 0.3,
                        "stream": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(sse_resp.status(), StatusCode::OK);
    assert!(
        sse_resp
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    assert_eq!(
        sse_resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-cache, no-transform"
    );
    assert_eq!(sse_resp.headers().get("x-accel-buffering").unwrap(), "no");

    let raw_sse_bytes = sse_resp.into_body().collect().await.unwrap().to_bytes();
    let raw_sse_str = std::str::from_utf8(&raw_sse_bytes).unwrap();
    let (frames, _, tail) = parse_sse_blocks(raw_sse_str);
    assert!(
        tail.trim().is_empty(),
        "incomplete trailing SSE block: {tail}"
    );
    assert!(frames.len() >= 3);

    // First frame: event: meta (flat JSON object, NOT externally tagged enum!)
    assert_eq!(frames[0].event, "meta");
    let meta_json: Value = serde_json::from_str(&frames[0].data).unwrap();
    let req_id = meta_json["requestId"].as_str().unwrap().to_string();
    assert!(!req_id.is_empty());
    assert_eq!(meta_json["model"], "deepseek-v4-pro");
    assert!(
        meta_json["keyMask"]
            .as_str()
            .unwrap()
            .starts_with("sk-pilot-")
    );
    assert!(meta_json["serverNowMs"].as_i64().unwrap() > 1_700_000_000_000);

    // Middle frames: event: delta
    let delta_frames: Vec<Value> = frames
        .iter()
        .filter(|f| f.event == "delta")
        .map(|f| serde_json::from_str::<Value>(&f.data).unwrap())
        .collect();
    assert!(!delta_frames.is_empty());
    assert!(delta_frames.iter().any(|d| {
        d["reasoning"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    }));
    assert!(delta_frames.iter().any(|d| {
        d["content"]
            .as_str()
            .map(|s| !s.is_empty())
            .unwrap_or(false)
    }));

    // Final frame: event: done
    let last_frame = frames.last().unwrap();
    assert_eq!(last_frame.event, "done");
    let done_json: Value = serde_json::from_str(&last_frame.data).unwrap();
    let cost_nano_usd = done_json["costNanoUsd"].as_i64().unwrap();
    let balance_after = done_json["balanceAfterNanoUsd"].as_i64().unwrap();
    assert!(cost_nano_usd > 0);
    assert!(done_json["promptTokens"].as_u64().unwrap() > 0);
    assert!(done_json["completionTokens"].as_u64().unwrap() > 0);
    assert_eq!(done_json["isEstimatedUsage"], false);
    assert!(done_json["tps"].as_f64().is_some());
    assert_eq!(balance_after, initial_balance - cost_nano_usd);

    // Verify own rawApiKey mode also works and disallowed model emits event: error
    let err_sse_resp = h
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
                        "rawApiKey": demo_raw_key,
                        "model": "gpt-6.2-sol",
                        "messages": [{ "role": "user", "content": "Disallowed model check" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(err_sse_resp.status(), StatusCode::OK);
    let err_bytes = err_sse_resp.into_body().collect().await.unwrap().to_bytes();
    let (err_frames, _, _) = parse_sse_blocks(std::str::from_utf8(&err_bytes).unwrap());
    assert_eq!(err_frames.first().unwrap().event, "meta");
    assert_eq!(err_frames.last().unwrap().event, "error");
    let err_payload: Value = serde_json::from_str(&err_frames.last().unwrap().data).unwrap();
    assert_eq!(err_payload["status"], 403);
    assert!(err_payload["code"].as_str().is_some());

    // Verify usage_logs persisted metadata ONLY and zero prompt text
    let (_, logs_body) = console_json(
        &h.app,
        Method::GET,
        &format!("/console/api/logs?q={req_id}"),
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    let logs_raw_json = logs_body.to_string();
    assert!(!logs_raw_json.contains("SECRET_USER_PROMPT_DO_NOT_LOG_98765"));
    assert_eq!(logs_body["items"].as_array().unwrap().len(), 1);
    assert_eq!(logs_body["items"][0]["costNanoUsd"], cost_nano_usd);

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn admin_live_sse_enforces_rbac_streams_meta_and_realtime_ticks_and_closes_on_shutdown() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "slice6_live_sse").await;

    let (_demo_key_id, demo_raw_key) = create_subkey_for(
        &h.app,
        &h.demo_cookie,
        &h.demo_csrf,
        "Live Traffic Subkey",
        60,
        None,
        vec!["gpt-6.2-sol"],
    )
    .await;

    // Seed one recent usage_logs entry within the last 5 seconds
    let seed_ts = now_ms() - 2_000;
    insert_log_row(
        &h.state.db,
        SeedLogRow {
            id: "ulg_seed_live_1",
            request_id: "req_seed_live_1",
            user_id: &h.demo_id,
            key_mask: "sk-pilot-seed...1111",
            model: "gpt-6.2-sol",
            status_code: 200,
            cost_nano_usd: 1_500,
            created_at_ms: seed_ts,
        },
    )
    .await;

    // 1. Regular tenant gets 403 FORBIDDEN on /admin/live/sse
    let (tenant_status, tenant_err) = console_json(
        &h.app,
        Method::GET,
        "/console/api/admin/live/sse",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(tenant_status, StatusCode::FORBIDDEN);
    assert_eq!(tenant_err["error"]["code"], "FORBIDDEN");

    // 2. Admin connects to /admin/live/sse
    let admin_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console/api/admin/live/sse")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(admin_resp.status(), StatusCode::OK);
    assert_eq!(
        admin_resp.headers().get(header::CACHE_CONTROL).unwrap(),
        "no-cache, no-transform"
    );
    assert_eq!(admin_resp.headers().get("x-accel-buffering").unwrap(), "no");

    let mut body_stream = admin_resp.into_body().into_data_stream();
    let mut sse_buf = String::new();

    async fn next_sse_events(
        stream: &mut (impl futures_util::Stream<Item = Result<bytes::Bytes, axum::Error>> + Unpin),
        buf: &mut String,
    ) -> Option<Vec<ParsedSseFrame>> {
        loop {
            let (events, _comments, rest) = parse_sse_blocks(buf);
            *buf = rest;
            if !events.is_empty() {
                return Some(events);
            }
            let chunk = tokio::time::timeout(Duration::from_secs(3), stream.next())
                .await
                .expect("timed out waiting for SSE frame")?;
            let bytes = chunk.expect("SSE body chunk error");
            buf.push_str(std::str::from_utf8(&bytes).unwrap());
        }
    }

    // 3. First frame MUST be `event: meta` with 30 buckets and recentEvents containing seeded log
    let first_batch = next_sse_events(&mut body_stream, &mut sse_buf)
        .await
        .expect("expected initial meta SSE frame");
    assert_eq!(first_batch[0].event, "meta");
    let meta_val: Value = serde_json::from_str(&first_batch[0].data).unwrap();
    let buckets = meta_val["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 30);
    for pair in buckets.windows(2) {
        assert_eq!(
            pair[1]["secondEpoch"].as_i64().unwrap() - pair[0]["secondEpoch"].as_i64().unwrap(),
            1
        );
        assert_eq!(pair[0]["label"].as_str().unwrap().len(), 8);
    }
    let recent_events = meta_val["recentEvents"].as_array().unwrap();
    assert!(
        recent_events
            .iter()
            .any(|ev| ev["requestId"] == "req_seed_live_1")
    );

    // 4. Trigger a live /v1/chat/completions request and verify realtime `event: tick` arrives
    let proxy_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/chat/completions")
                .header(header::AUTHORIZATION, format!("Bearer {demo_raw_key}"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "model": "gpt-6.2-sol",
                        "stream": false,
                        "messages": [{ "role": "user", "content": "Ping live traffic monitor" }]
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(proxy_resp.status(), StatusCode::OK);
    let _ = proxy_resp.into_body().collect().await.unwrap();

    let mut saw_live_event_tick = false;
    for _ in 0..5 {
        let batch = next_sse_events(&mut body_stream, &mut sse_buf)
            .await
            .expect("expected tick frame");
        for frame in batch {
            if frame.event == "tick" {
                let tick_val: Value = serde_json::from_str(&frame.data).unwrap();
                assert!(tick_val["bucket"]["secondEpoch"].as_i64().unwrap() > 0);
                if tick_val["latestEvent"]["model"] == "gpt-6.2-sol" {
                    assert_eq!(tick_val["latestEvent"]["statusCode"], 200);
                    assert!(tick_val["bucket"]["requests"].as_i64().unwrap() >= 1);
                    assert!(tick_val["bucket"]["tokens"].as_i64().unwrap() > 0);
                    saw_live_event_tick = true;
                }
            }
        }
        if saw_live_event_tick {
            break;
        }
    }
    assert!(
        saw_live_event_tick,
        "did not receive live `event: tick` carrying completed proxy request"
    );

    // 5. Initiate graceful shutdown -> must immediately emit `event: done` (`{"reason":"server_shutdown"}`) and close!
    h.state.initiate_shutdown();

    let shutdown_batch = tokio::time::timeout(
        Duration::from_millis(500),
        next_sse_events(&mut body_stream, &mut sse_buf),
    )
    .await
    .expect("SSE stream did not emit shutdown frame promptly")
    .expect("expected `event: done` frame before stream closure");

    let done_frame = shutdown_batch
        .iter()
        .find(|f| f.event == "done")
        .expect("expected `event: done` frame");
    let done_json: Value = serde_json::from_str(&done_frame.data).unwrap();
    assert_eq!(done_json["reason"], "server_shutdown");

    let next_after_done = tokio::time::timeout(Duration::from_millis(500), body_stream.next())
        .await
        .expect("SSE stream hung instead of closing after `event: done`");
    assert!(
        next_after_done.is_none(),
        "expected SSE stream to terminate cleanly after `event: done`"
    );

    // 6. Connecting to /admin/live/sse while already shutting down immediately emits `done` and closes
    let post_shutdown_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console/api/admin/live/sse")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::COOKIE, &h.admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_shutdown_resp.status(), StatusCode::OK);
    let post_bytes = tokio::time::timeout(
        Duration::from_millis(500),
        post_shutdown_resp.into_body().collect(),
    )
    .await
    .expect("post-shutdown /admin/live/sse must close immediately")
    .unwrap()
    .to_bytes();
    let (post_frames, _, _) = parse_sse_blocks(std::str::from_utf8(&post_bytes).unwrap());
    assert!(post_frames.iter().any(|f| f.event == "done"));

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn playground_sse_client_disconnect_drops_stream_and_settles_client_disconnected() {
    let dir = TempDir::new().unwrap();
    let h = spawn_harness(&dir, "slice6_pg_drop").await;

    let (demo_key_id, _) = create_subkey_for(
        &h.app,
        &h.demo_cookie,
        &h.demo_csrf,
        "Slow Stream Key",
        60,
        None,
        vec!["deepseek-v4-pro"],
    )
    .await;

    sqlx::query("UPDATE channels SET base_url = 'mock://slow-stream?chunk_delay_ms=80&chunks=25'")
        .execute(&h.state.db.writer)
        .await
        .unwrap();

    let sse_resp = h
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
                        "virtualKeyId": demo_key_id,
                        "model": "deepseek-v4-pro",
                        "messages": [{ "role": "user", "content": "Stream slowly then abort" }],
                        "stream": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), StatusCode::OK);

    let mut data_stream = sse_resp.into_body().into_data_stream();
    let mut partial_buf = String::new();
    let mut req_id = String::new();

    // Read until we have seen `meta` and at least 1 `delta`, then drop the HTTP body stream!
    for _ in 0..10 {
        let chunk = tokio::time::timeout(Duration::from_secs(2), data_stream.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        partial_buf.push_str(std::str::from_utf8(&chunk).unwrap());
        let (frames, _, _) = parse_sse_blocks(&partial_buf);
        if let Some(meta) = frames.iter().find(|f| f.event == "meta") {
            let v: Value = serde_json::from_str(&meta.data).unwrap();
            req_id = v["requestId"].as_str().unwrap().to_string();
        }
        if !req_id.is_empty() && frames.iter().any(|f| f.event == "delta") {
            break;
        }
    }
    assert!(!req_id.is_empty());
    drop(data_stream);

    // Wait briefly for the spawned Drop settlement task to commit
    let mut settled_err_code: Option<String> = None;
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(25)).await;
        let row: Option<Option<String>> =
            sqlx::query_scalar("SELECT error_code FROM usage_logs WHERE request_id = ?")
                .bind(&req_id)
                .fetch_optional(&h.state.db.reader)
                .await
                .unwrap();
        if let Some(code) = row {
            settled_err_code = code;
            break;
        }
    }
    assert_eq!(settled_err_code.as_deref(), Some("CLIENT_DISCONNECTED"));

    h.state.db.shutdown().await.unwrap();
}
