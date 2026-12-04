#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::shared::config::{AppConfig, CliArgs};
use pilot_gate::shared::crypto;
use pilot_gate::shared::db::DbPools;
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tower::ServiceExt;

struct TestApp {
    state: AppState,
    app: Router,
    admin_cookie: String,
    admin_csrf: String,
}

async fn spawn_app(dir: &TempDir, dev: bool, allow_private_upstream: bool) -> TestApp {
    let db_name = format!("slice4_{dev}_{allow_private_upstream}.db");
    let db_path = dir.path().join(db_name);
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
        admin_email: Some("admin@pilot.example".to_string()),
        admin_password: Some("StrongProdPass#2026".to_string()),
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

    let state = AppState::new(config, db).expect("build AppState");
    let app = build_app(state.clone()).unwrap();

    let (admin_cookie, admin_csrf) =
        login_and_get_session(&app, "admin@pilot.example", "StrongProdPass#2026").await;

    TestApp {
        state,
        app,
        admin_cookie,
        admin_csrf,
    }
}

async fn login_and_get_session(app: &Router, email: &str, password: &str) -> (String, String) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .body(Body::from(
                    json!({ "email": email, "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string();

    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let csrf = body["session"]["csrfToken"].as_str().unwrap().to_string();

    (set_cookie, csrf)
}

async fn send_admin_json(
    t: &TestApp,
    method: Method,
    uri: &str,
    payload: Option<Value>,
) -> (StatusCode, Value, usize) {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &t.admin_cookie);

    if matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        builder = builder
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .header("x-csrf-token", &t.admin_csrf);
    }

    let body = if let Some(val) = payload {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(val.to_string())
    } else {
        Body::empty()
    };

    let resp = t
        .app
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let len = bytes.len();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap()
    };
    (status, parsed, len)
}

#[tokio::test]
async fn rbac_and_csrf_guards_protect_all_channel_and_pricing_endpoints() {
    let dir = TempDir::new().unwrap();
    let t = spawn_app(&dir, true, false).await;

    // 1. Unauthenticated request -> 401 SESSION_EXPIRED
    let unauth = t
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console/api/admin/channels")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Missing X-CSRF-Token on write -> 403 CSRF_TOKEN_INVALID
    let no_csrf = t
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/console/api/admin/pricings/gpt-4o-mini")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::COOKIE, &t.admin_cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "displayName": "GPT-4o mini",
                        "inputNanoPer1m": 150_000_000,
                        "outputNanoPer1m": 600_000_000,
                        "enabled": true
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(no_csrf.status(), StatusCode::FORBIDDEN);

    // 3. Regular non-admin tenant user -> 403 FORBIDDEN on both GET and POST
    sqlx::query(
        "INSERT INTO invite_codes (code, note, created_by, created_at_ms)
         VALUES ('INV-SLICE4-USER', 'test', (SELECT id FROM users WHERE role = 'admin' LIMIT 1), 1000)",
    )
    .execute(&t.state.db.writer)
    .await
    .unwrap();

    let reg_resp = t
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
                        "email": "tenant@pilot.example",
                        "displayName": "Tenant User",
                        "password": "TenantPassword#2026",
                        "inviteCode": "INV-SLICE4-USER"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::CREATED);
    let user_cookie = reg_resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string();
    let reg_bytes = reg_resp.into_body().collect().await.unwrap().to_bytes();
    let reg_json: Value = serde_json::from_slice(&reg_bytes).unwrap();
    let user_csrf = reg_json["session"]["csrfToken"]
        .as_str()
        .unwrap()
        .to_string();

    for path in ["/console/api/admin/channels", "/console/api/admin/pricings"] {
        let forbidden = t
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(path)
                    .header(header::COOKIE, &user_cookie)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
        let bytes = forbidden.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["code"], "FORBIDDEN");
    }

    // Standard tenant with valid Origin + valid CSRF token MUST still receive 403 FORBIDDEN on ALL admin write routes
    let write_probes: Vec<(Method, &str, Option<Value>)> = vec![
        (
            Method::POST,
            "/console/api/admin/channels",
            Some(json!({
                "name": "Unauthorized Channel",
                "baseUrl": "https://api.openai.com/v1",
                "priority": 1,
                "weight": 100,
                "modelMap": {}
            })),
        ),
        (
            Method::PATCH,
            "/console/api/admin/channels/ch_any",
            Some(json!({ "expectedVersion": 1, "enabled": false })),
        ),
        (Method::DELETE, "/console/api/admin/channels/ch_any", None),
        (
            Method::POST,
            "/console/api/admin/channels/ch_any/keys",
            Some(json!({ "label": "rogue", "secret": "sk-rogue-12345678" })),
        ),
        (
            Method::PATCH,
            "/console/api/admin/channels/ch_any/keys/ck_any",
            Some(json!({ "enabled": false })),
        ),
        (
            Method::DELETE,
            "/console/api/admin/channels/ch_any/keys/ck_any",
            None,
        ),
        (
            Method::POST,
            "/console/api/admin/channels/ch_any/keys/ck_any/clear-cooldown",
            None,
        ),
        (
            Method::PUT,
            "/console/api/admin/pricings/gpt-4o-mini",
            Some(json!({
                "displayName": "Rogue Price",
                "inputNanoPer1m": 1,
                "outputNanoPer1m": 1,
                "enabled": true
            })),
        ),
        (
            Method::DELETE,
            "/console/api/admin/pricings/gpt-4o-mini",
            None,
        ),
    ];

    for (method, path, payload) in write_probes {
        let mut req_builder = Request::builder()
            .method(method.clone())
            .uri(path)
            .header(header::HOST, "127.0.0.1:8080")
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .header(header::COOKIE, &user_cookie)
            .header("x-csrf-token", &user_csrf);

        let req_body = if let Some(val) = payload {
            req_builder = req_builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(val.to_string())
        } else {
            Body::empty()
        };

        let forbidden = t
            .app
            .clone()
            .oneshot(req_builder.body(req_body).unwrap())
            .await
            .unwrap();
        assert_eq!(
            forbidden.status(),
            StatusCode::FORBIDDEN,
            "non-admin {method} {path} must return 403 FORBIDDEN"
        );
        let bytes = forbidden.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["code"], "FORBIDDEN");
    }

    t.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn ssrf_matrix_enforced_across_prod_dev_and_allow_private_upstream_modes() {
    let dir = TempDir::new().unwrap();

    // Mode A: Production (dev=false, allow_private_upstream=false)
    let prod = spawn_app(&dir, false, false).await;
    for blocked_url in [
        "http://127.0.0.1:11434/v1",
        "http://[::ffff:127.0.0.1]:11434/v1",
        "http://10.0.0.1:8000/v1",
        "http://192.168.1.1:8000/v1",
        "http://169.254.169.254/latest/meta-data/",
        "mock://deterministic",
    ] {
        let (status, body, _) = send_admin_json(
            &prod,
            Method::POST,
            "/console/api/admin/channels",
            Some(json!({
                "name": "Blocked Channel",
                "baseUrl": blocked_url,
                "priority": 1,
                "weight": 100,
                "modelMap": {}
            })),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "URL {blocked_url} must fail"
        );
        assert_eq!(body["error"]["code"], "SSRF_BLOCKED");
        assert!(body["error"]["fields"]["baseUrl"].is_string());
    }
    prod.state.db.shutdown().await.unwrap();

    // Mode B: Prod with --allow-private-upstream=true -> allows 127.0.0.1:11434, STILL blocks 169.254.169.254 & mock://
    let lan = spawn_app(&dir, false, true).await;
    let (status_ollama, ollama_body, _) = send_admin_json(
        &lan,
        Method::POST,
        "/console/api/admin/channels",
        Some(json!({
            "name": "Local Ollama",
            "baseUrl": "http://127.0.0.1:11434/v1/",
            "priority": 1,
            "weight": 100,
            "modelMap": { "llama3": "llama3.3:70b" }
        })),
    )
    .await;
    assert_eq!(status_ollama, StatusCode::CREATED);
    assert_eq!(
        ollama_body["channel"]["baseUrl"],
        "http://127.0.0.1:11434/v1"
    );

    let (status_imds, imds_body, _) = send_admin_json(
        &lan,
        Method::POST,
        "/console/api/admin/channels",
        Some(json!({
            "name": "AWS IMDS SSRF",
            "baseUrl": "http://169.254.169.254/latest/meta-data/",
            "priority": 1,
            "weight": 100,
            "modelMap": {}
        })),
    )
    .await;
    assert_eq!(status_imds, StatusCode::BAD_REQUEST);
    assert_eq!(imds_body["error"]["code"], "SSRF_BLOCKED");

    let (status_mock_in_prod, _, _) = send_admin_json(
        &lan,
        Method::POST,
        "/console/api/admin/channels",
        Some(json!({
            "name": "Mock in Prod",
            "baseUrl": "mock://deterministic",
            "priority": 1,
            "weight": 100,
            "modelMap": {}
        })),
    )
    .await;
    assert_eq!(status_mock_in_prod, StatusCode::BAD_REQUEST);
    lan.state.db.shutdown().await.unwrap();

    // Mode C: --dev (dev=true, allow_private_upstream=false) -> allows mock://, blocks 127.0.0.1 & 169.254.169.254
    let dev = spawn_app(&dir, true, false).await;
    let (status_mock_dev, mock_body, _) = send_admin_json(
        &dev,
        Method::POST,
        "/console/api/admin/channels",
        Some(json!({
            "name": "Dev Mock Channel",
            "baseUrl": "mock://deterministic",
            "priority": 2,
            "weight": 50,
            "modelMap": {}
        })),
    )
    .await;
    assert_eq!(status_mock_dev, StatusCode::CREATED);
    assert_eq!(mock_body["channel"]["baseUrl"], "mock://deterministic");
    dev.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn channel_key_aes_gcm_encryption_zero_leak_optimistic_lock_and_clear_cooldown_lifecycle() {
    let dir = TempDir::new().unwrap();
    let t = spawn_app(&dir, true, false).await;

    let raw_secret_1 = "sk-proj-live-alpha-secret-key-99887766";
    let raw_secret_2 = "sk-proj-live-beta-secret-key-11223344";
    let rotated_secret = "sk-proj-live-rotated-secret-key-55667788";

    // 1. Create channel with initial key
    let (status, create_body, _) = send_admin_json(
        &t,
        Method::POST,
        "/console/api/admin/channels",
        Some(json!({
            "name": "OpenAI US-East Primary",
            "baseUrl": "https://api.openai.com/v1",
            "priority": 1,
            "weight": 200,
            "enabled": true,
            "modelMap": {
                "gpt-4o": "gpt-4o-2024-11-20",
                "gpt-4o-mini": "gpt-4o-mini-2024-07-18"
            },
            "timeoutMs": 45000,
            "initialKeys": [
                { "label": "Tier-5 Key #1", "secret": raw_secret_1 }
            ]
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let raw_json_text = create_body.to_string();
    assert!(!raw_json_text.contains(raw_secret_1));

    let channel_id = create_body["channel"]["id"].as_str().unwrap().to_string();
    assert_eq!(create_body["channel"]["version"], 1);
    assert_eq!(create_body["channel"]["timeoutMs"], 45_000);
    assert_eq!(create_body["channel"]["keys"].as_array().unwrap().len(), 1);
    let key1_id = create_body["channel"]["keys"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(create_body["channel"]["keys"][0]["hasSecret"], true);
    assert_eq!(
        create_body["channel"]["keys"][0]["keyMask"],
        crypto::mask_secret(raw_secret_1)
    );

    // Verify SQLite stores AES-256-GCM ciphertext BLOB, NOT plaintext!
    let db_row = sqlx::query("SELECT key_ciphertext, key_mask FROM channel_keys WHERE id = ?")
        .bind(&key1_id)
        .fetch_one(&t.state.db.reader)
        .await
        .unwrap();
    let blob_before: Vec<u8> = db_row.get("key_ciphertext");
    assert_ne!(blob_before.as_slice(), raw_secret_1.as_bytes());
    assert!(
        !String::from_utf8_lossy(&blob_before).contains("sk-proj-live"),
        "SQLite BLOB must be encrypted ciphertext"
    );
    let decrypted = crypto::decrypt_secret(&t.state.config.master_key, &blob_before).unwrap();
    assert_eq!(decrypted, raw_secret_1);

    // 2. PATCH channel with matching expectedVersion=1 -> version becomes 2; stale expectedVersion=1 -> 412
    let (patch_ok_status, patch_ok_body, _) = send_admin_json(
        &t,
        Method::PATCH,
        &format!("/console/api/admin/channels/{channel_id}"),
        Some(json!({
            "expectedVersion": 1,
            "weight": 350,
            "name": "OpenAI US-East Updated"
        })),
    )
    .await;
    assert_eq!(patch_ok_status, StatusCode::OK);
    assert_eq!(patch_ok_body["channel"]["version"], 2);
    assert_eq!(patch_ok_body["channel"]["weight"], 350);
    assert_eq!(patch_ok_body["channel"]["name"], "OpenAI US-East Updated");

    let (stale_status, stale_body, _) = send_admin_json(
        &t,
        Method::PATCH,
        &format!("/console/api/admin/channels/{channel_id}"),
        Some(json!({
            "expectedVersion": 1,
            "weight": 500
        })),
    )
    .await;
    assert_eq!(stale_status, StatusCode::PRECONDITION_FAILED);
    assert_eq!(stale_body["error"]["code"], "CONFLICT_STALE_VERSION");

    // SSRF check also applies on PATCH baseUrl
    let (patch_ssrf_status, patch_ssrf_body, _) = send_admin_json(
        &t,
        Method::PATCH,
        &format!("/console/api/admin/channels/{channel_id}"),
        Some(json!({
            "expectedVersion": 2,
            "baseUrl": "http://127.0.0.1:8080/v1"
        })),
    )
    .await;
    assert_eq!(patch_ssrf_status, StatusCode::BAD_REQUEST);
    assert_eq!(patch_ssrf_body["error"]["code"], "SSRF_BLOCKED");

    // 3. POST add second key to pool
    let (add_key_status, add_key_body, _) = send_admin_json(
        &t,
        Method::POST,
        &format!("/console/api/admin/channels/{channel_id}/keys"),
        Some(json!({
            "label": "Tier-5 Key #2",
            "secret": raw_secret_2
        })),
    )
    .await;
    assert_eq!(add_key_status, StatusCode::CREATED);
    assert!(!add_key_body.to_string().contains(raw_secret_2));
    let key2_id = add_key_body["key"]["id"].as_str().unwrap().to_string();

    // 4. PATCH key1 with omitted/empty secret MUST preserve exact existing ciphertext!
    let (patch_k1_status, patch_k1_body, _) = send_admin_json(
        &t,
        Method::PATCH,
        &format!("/console/api/admin/channels/{channel_id}/keys/{key1_id}"),
        Some(json!({
            "label": "Renamed Without Rotating Secret",
            "secret": "",
            "enabled": false
        })),
    )
    .await;
    assert_eq!(patch_k1_status, StatusCode::OK);
    assert_eq!(
        patch_k1_body["key"]["label"],
        "Renamed Without Rotating Secret"
    );
    assert_eq!(patch_k1_body["key"]["enabled"], false);
    assert_eq!(
        patch_k1_body["key"]["keyMask"],
        crypto::mask_secret(raw_secret_1)
    );

    let blob_after_empty_secret: Vec<u8> =
        sqlx::query_scalar("SELECT key_ciphertext FROM channel_keys WHERE id = ?")
            .bind(&key1_id)
            .fetch_one(&t.state.db.reader)
            .await
            .unwrap();
    assert_eq!(
        blob_before, blob_after_empty_secret,
        "omitted/empty secret MUST preserve original AES-GCM ciphertext bytes"
    );

    // PATCH key1 with a non-empty secret rotates ciphertext and updates mask
    let (rot_status, rot_body, _) = send_admin_json(
        &t,
        Method::PATCH,
        &format!("/console/api/admin/channels/{channel_id}/keys/{key1_id}"),
        Some(json!({
            "secret": rotated_secret,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(rot_status, StatusCode::OK);
    assert!(!rot_body.to_string().contains(rotated_secret));
    assert_eq!(
        rot_body["key"]["keyMask"],
        crypto::mask_secret(rotated_secret)
    );
    let blob_rotated: Vec<u8> =
        sqlx::query_scalar("SELECT key_ciphertext FROM channel_keys WHERE id = ?")
            .bind(&key1_id)
            .fetch_one(&t.state.db.reader)
            .await
            .unwrap();
    assert_ne!(blob_before, blob_rotated);
    assert_eq!(
        crypto::decrypt_secret(&t.state.config.master_key, &blob_rotated).unwrap(),
        rotated_secret
    );

    // 5. Simulate cooldown on key2 and verify POST clear-cooldown resets all 3 failure columns
    sqlx::query(
        "UPDATE channel_keys
         SET cooldown_until_ms = 9999999999999, consecutive_failures = 4, last_error = 'Upstream 429'
         WHERE id = ?",
    )
    .bind(&key2_id)
    .execute(&t.state.db.writer)
    .await
    .unwrap();

    let (clear_status, clear_body, _) = send_admin_json(
        &t,
        Method::POST,
        &format!("/console/api/admin/channels/{channel_id}/keys/{key2_id}/clear-cooldown"),
        None,
    )
    .await;
    assert_eq!(clear_status, StatusCode::OK);
    assert!(clear_body["key"]["cooldownUntilMs"].is_null());
    assert_eq!(clear_body["key"]["consecutiveFailures"], 0);
    assert!(clear_body["key"]["lastError"].is_null());

    // 6. GET /admin/channels lists channels + keys without any plaintext or ciphertext leak
    let (list_status, list_body, _) =
        send_admin_json(&t, Method::GET, "/console/api/admin/channels", None).await;
    assert_eq!(list_status, StatusCode::OK);
    let list_str = list_body.to_string();
    assert!(!list_str.contains(raw_secret_1));
    assert!(!list_str.contains(raw_secret_2));
    assert!(!list_str.contains(rotated_secret));
    assert_eq!(list_body["channels"].as_array().unwrap().len(), 1);
    assert_eq!(
        list_body["channels"][0]["keys"].as_array().unwrap().len(),
        2
    );

    // 7. DELETE key2 returns 204 strictly 0-byte body; DELETE channel cascades remaining keys
    let (del_key_status, _, del_key_len) = send_admin_json(
        &t,
        Method::DELETE,
        &format!("/console/api/admin/channels/{channel_id}/keys/{key2_id}"),
        None,
    )
    .await;
    assert_eq!(del_key_status, StatusCode::NO_CONTENT);
    assert_eq!(del_key_len, 0);

    let (del_ch_status, _, del_ch_len) = send_admin_json(
        &t,
        Method::DELETE,
        &format!("/console/api/admin/channels/{channel_id}"),
        None,
    )
    .await;
    assert_eq!(del_ch_status, StatusCode::NO_CONTENT);
    assert_eq!(del_ch_len, 0);

    let remaining_keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM channel_keys")
        .fetch_one(&t.state.db.reader)
        .await
        .unwrap();
    assert_eq!(remaining_keys, 0);

    t.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn model_pricings_crud_and_bootstrap_visibility_work_cleanly() {
    let dir = TempDir::new().unwrap();
    let t = spawn_app(&dir, true, false).await;

    // 1. PUT create pricing
    let (put1_status, put1_body, _) = send_admin_json(
        &t,
        Method::PUT,
        "/console/api/admin/pricings/gpt-4o-mini",
        Some(json!({
            "displayName": "GPT-4o mini",
            "inputNanoPer1m": 150_000_000_i64,
            "outputNanoPer1m": 600_000_000_i64,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(put1_status, StatusCode::OK);
    assert_eq!(put1_body["pricing"]["modelId"], "gpt-4o-mini");
    assert_eq!(put1_body["pricing"]["inputNanoPer1m"], 150_000_000_i64);
    assert_eq!(put1_body["pricing"]["outputNanoPer1m"], 600_000_000_i64);
    assert_eq!(put1_body["pricing"]["enabled"], true);

    // Negative price must be rejected with 400 VALIDATION_FAILED
    let (bad_status, bad_body, _) = send_admin_json(
        &t,
        Method::PUT,
        "/console/api/admin/pricings/bad-model",
        Some(json!({
            "displayName": "Bad",
            "inputNanoPer1m": -1,
            "outputNanoPer1m": 100,
            "enabled": true
        })),
    )
    .await;
    assert_eq!(bad_status, StatusCode::BAD_REQUEST);
    assert_eq!(bad_body["error"]["code"], "VALIDATION_FAILED");

    // 2. PUT update existing pricing (disable or update price)
    let (put2_status, put2_body, _) = send_admin_json(
        &t,
        Method::PUT,
        "/console/api/admin/pricings/deepseek-v3",
        Some(json!({
            "displayName": "DeepSeek V3",
            "inputNanoPer1m": 270_000_000_i64,
            "outputNanoPer1m": 1_100_000_000_i64,
            "enabled": false
        })),
    )
    .await;
    assert_eq!(put2_status, StatusCode::OK);
    assert_eq!(put2_body["pricing"]["enabled"], false);

    // 3. GET /admin/pricings returns both enabled and disabled pricings ordered by modelId
    let (list_status, list_body, _) =
        send_admin_json(&t, Method::GET, "/console/api/admin/pricings", None).await;
    assert_eq!(list_status, StatusCode::OK);
    let pricings = list_body["pricings"].as_array().unwrap();
    assert_eq!(pricings.len(), 2);
    assert_eq!(pricings[0]["modelId"], "deepseek-v3");
    assert_eq!(pricings[1]["modelId"], "gpt-4o-mini");

    // GET /bootstrap only exposes enabled models (`gpt-4o-mini`)
    let (boot_status, boot_body, _) =
        send_admin_json(&t, Method::GET, "/console/api/bootstrap", None).await;
    assert_eq!(boot_status, StatusCode::OK);
    let avail = boot_body["availableModels"].as_array().unwrap();
    assert_eq!(avail.len(), 1);
    assert_eq!(avail[0]["modelId"], "gpt-4o-mini");

    // 4. DELETE /admin/pricings/{modelId} -> 204 0-byte body; second DELETE -> 404 NOT_FOUND
    let (del_status, _, del_len) = send_admin_json(
        &t,
        Method::DELETE,
        "/console/api/admin/pricings/deepseek-v3",
        None,
    )
    .await;
    assert_eq!(del_status, StatusCode::NO_CONTENT);
    assert_eq!(del_len, 0);

    let (del_again_status, del_again_body, _) = send_admin_json(
        &t,
        Method::DELETE,
        "/console/api/admin/pricings/deepseek-v3",
        None,
    )
    .await;
    assert_eq!(del_again_status, StatusCode::NOT_FOUND);
    assert_eq!(del_again_body["error"]["code"], "NOT_FOUND");

    t.state.db.shutdown().await.unwrap();
}
