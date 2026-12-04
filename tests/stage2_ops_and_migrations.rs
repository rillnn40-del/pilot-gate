#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::features::channels::ensure_dev_channels_and_pricings;
use pilot_gate::shared::config::{AppConfig, CliArgs};
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::money::NANO_PER_USD;
use serde_json::{Value, json};
use sqlx::Row;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

struct Stage2Harness {
    state: AppState,
    app: Router,
    admin_id: String,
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

async fn console_req(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: &str,
    csrf: &str,
    payload: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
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
    let headers = resp.headers().clone();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, headers, parsed)
}

async fn spawn_stage2_harness(
    dir: &TempDir,
    label: &str,
    allow_private_upstream: bool,
) -> Stage2Harness {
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

    let (admin_id, admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;
    let (demo_id, demo_cookie, demo_csrf) =
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    Stage2Harness {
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

#[tokio::test]
async fn migration_0003_upgrades_v2_db_losslessly_and_dev_seeds_modern_plus_legacy_models() {
    let db = DbPools::connect("sqlite::memory:").await.unwrap();

    let mut v2_only = pilot_gate::shared::db::embedded_migrator();
    v2_only.migrations.to_mut().truncate(2);
    v2_only.run(&db.writer).await.unwrap();

    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
         VALUES ('u_v2', 'v2@pilot.local', 'V2 User', 'hash', 'admin', 'active', 0, 100, 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO channels (id, name, base_url, priority, weight, enabled, inject_include_usage, model_map_json, timeout_ms, version, created_at_ms, updated_at_ms)
         VALUES ('ch_v2', 'Legacy V2 Channel', 'https://api.openai.com/v1', 1, 100, 1, 1, '{}', 30000, 1, 100, 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO invite_codes (code, note, created_by, created_at_ms)
         VALUES ('INV-V200-0001', 'v2', 'u_v2', 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO redemption_codes (code, amount_nano_usd, batch_tag, created_by, created_at_ms)
         VALUES ('RDM-V200-0001', 1000000000, 'v2', 'u_v2', 100)",
    )
    .execute(&db.writer)
    .await
    .unwrap();

    // Run full migrations including 0003
    db.run_migrations().await.unwrap();

    let ch_row = sqlx::query(
        "SELECT upstream_protocol, use_outbound_proxy FROM channels WHERE id = 'ch_v2'",
    )
    .fetch_one(&db.reader)
    .await
    .unwrap();
    assert_eq!(ch_row.get::<String, _>("upstream_protocol"), "openai");
    assert_eq!(ch_row.get::<i64, _>("use_outbound_proxy"), 1);

    let inv_revoked: Option<i64> =
        sqlx::query_scalar("SELECT revoked_at_ms FROM invite_codes WHERE code = 'INV-V200-0001'")
            .fetch_one(&db.reader)
            .await
            .unwrap();
    assert!(inv_revoked.is_none());

    let rdm_revoked: Option<i64> = sqlx::query_scalar(
        "SELECT revoked_at_ms FROM redemption_codes WHERE code = 'RDM-V200-0001'",
    )
    .fetch_one(&db.reader)
    .await
    .unwrap();
    assert!(rdm_revoked.is_none());

    db.shutdown().await.unwrap();

    // Also verify --dev seed models keep legacy 4 IDs + add flagship 2026 models
    let dir = TempDir::new().unwrap();
    let h = spawn_stage2_harness(&dir, "seed_models_check", false).await;
    let (st, _, body) = console_req(
        &h.app,
        Method::GET,
        "/console/api/admin/pricings",
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let model_ids: Vec<&str> = body["pricings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["modelId"].as_str().unwrap())
        .collect();
    for required in [
        "gpt-6.2-sol",
        "gpt-6.2-astra",
        "claude-opus-5-5",
        "claude-sonnet-5-5",
        "claude-haiku-5-5",
        "deepseek-v4-pro",
        "deepseek-v4-flash",
        "text-embedding-3-small",
    ] {
        assert!(
            model_ids.contains(&required),
            "expected seeded model '{required}' in {model_ids:?}"
        );
    }
    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn self_password_change_and_admin_tenant_password_reset_manage_sessions_securely() {
    let dir = TempDir::new().unwrap();
    let h = spawn_stage2_harness(&dir, "password_ops", false).await;

    // Open a second device session for demo tenant
    let (_uid2, demo_cookie_device2, _demo_csrf_device2) =
        login_console(&h.app, "demo@pilot.local", "pilot-user-dev").await;

    // 1. Wrong currentPassword returns 401 INVALID_CREDENTIALS WITHOUT clearing current session cookie!
    let (wrong_st, wrong_hdrs, wrong_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/auth/password",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({
            "currentPassword": "wrong-current-pass",
            "newPassword": "NewTenantStrong#2026"
        })),
    )
    .await;
    assert_eq!(wrong_st, StatusCode::UNAUTHORIZED);
    assert_eq!(wrong_body["error"]["code"], "INVALID_CREDENTIALS");
    assert!(
        wrong_hdrs.get(header::SET_COOKIE).is_none(),
        "wrong currentPassword must NOT clear active session cookie"
    );

    // Current session MUST still be valid after wrong password attempt
    let (boot_st, _, _) = console_req(
        &h.app,
        Method::GET,
        "/console/api/bootstrap",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(boot_st, StatusCode::OK);

    // 2. Weak or identical newPassword returns 400 VALIDATION_FAILED
    for bad_new in ["1234567", "password123", "pilot-user-dev"] {
        let (bad_st, _, bad_body) = console_req(
            &h.app,
            Method::POST,
            "/console/api/auth/password",
            &h.demo_cookie,
            &h.demo_csrf,
            Some(json!({
                "currentPassword": "pilot-user-dev",
                "newPassword": bad_new
            })),
        )
        .await;
        assert_eq!(
            bad_st,
            StatusCode::BAD_REQUEST,
            "expected 400 for {bad_new}"
        );
        assert_eq!(bad_body["error"]["code"], "VALIDATION_FAILED");
    }

    // 3. Valid password change keeps current device session alive AND kicks device 2!
    let (ok_st, _, ok_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/auth/password",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({
            "currentPassword": "pilot-user-dev",
            "newPassword": "NewTenantStrong#2026"
        })),
    )
    .await;
    assert_eq!(ok_st, StatusCode::OK);
    assert!(ok_body["serverNowMs"].as_i64().unwrap() > 0);

    let (d1_boot, _, _) = console_req(
        &h.app,
        Method::GET,
        "/console/api/bootstrap",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(d1_boot, StatusCode::OK, "current session must stay active");

    let (d2_boot, _, _) = console_req(
        &h.app,
        Method::GET,
        "/console/api/bootstrap",
        &demo_cookie_device2,
        "",
        None,
    )
    .await;
    assert_eq!(
        d2_boot,
        StatusCode::UNAUTHORIZED,
        "other device session must be revoked on password change"
    );

    // 4. Admin reset-password: RBAC (tenant 403), self-reset guard (400), 404, and full session wipe
    let (rbac_st, _, _) = console_req(
        &h.app,
        Method::POST,
        &format!(
            "/console/api/admin/tenants/users/{}/reset-password",
            h.admin_id
        ),
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({ "newPassword": "AnotherStrongPass#99" })),
    )
    .await;
    assert_eq!(rbac_st, StatusCode::FORBIDDEN);

    let (self_st, _, self_body) = console_req(
        &h.app,
        Method::POST,
        &format!(
            "/console/api/admin/tenants/users/{}/reset-password",
            h.admin_id
        ),
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({ "newPassword": "AnotherStrongPass#99" })),
    )
    .await;
    assert_eq!(self_st, StatusCode::BAD_REQUEST);
    assert_eq!(self_body["error"]["code"], "VALIDATION_FAILED");

    let (nf_st, _, _) = console_req(
        &h.app,
        Method::POST,
        "/console/api/admin/tenants/users/usr_missing_404/reset-password",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({ "newPassword": "AnotherStrongPass#99" })),
    )
    .await;
    assert_eq!(nf_st, StatusCode::NOT_FOUND);

    let (rst_st, _, _) = console_req(
        &h.app,
        Method::POST,
        &format!(
            "/console/api/admin/tenants/users/{}/reset-password",
            h.demo_id
        ),
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({ "newPassword": "AdminResetStrong#2026" })),
    )
    .await;
    assert_eq!(rst_st, StatusCode::OK);

    // Demo's remaining session is now revoked, and login works with AdminResetStrong#2026
    let (after_rst_boot, _, _) = console_req(
        &h.app,
        Method::GET,
        "/console/api/bootstrap",
        &h.demo_cookie,
        &h.demo_csrf,
        None,
    )
    .await;
    assert_eq!(after_rst_boot, StatusCode::UNAUTHORIZED);

    let (_uid3, _cookie3, _csrf3) =
        login_console(&h.app, "demo@pilot.local", "AdminResetStrong#2026").await;

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn voucher_revocation_and_bounded_tenants_summary_enforce_all_invariants() {
    let dir = TempDir::new().unwrap();
    let h = spawn_stage2_harness(&dir, "voucher_revoke_and_summary", false).await;

    // Issue 3 invites and 3 redemptions ($5 each)
    let (inv_st, _, inv_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/admin/codes/invites",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({ "count": 3, "note": "ops batch" })),
    )
    .await;
    assert_eq!(inv_st, StatusCode::CREATED);
    let inv_to_revoke = inv_body["codes"][0]["code"].as_str().unwrap().to_string();
    let inv_to_use = inv_body["codes"][1]["code"].as_str().unwrap().to_string();

    let (rdm_st, _, rdm_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/admin/codes/redemptions",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "count": 3,
            "amountNanoUsd": 5 * NANO_PER_USD,
            "batchTag": "promo"
        })),
    )
    .await;
    assert_eq!(rdm_st, StatusCode::CREATED);
    let rdm_to_revoke = rdm_body["codes"][0]["code"].as_str().unwrap().to_string();
    let rdm_to_use = rdm_body["codes"][1]["code"].as_str().unwrap().to_string();

    // 1. Revoke unused invite & redemption (idempotent on 2nd call)
    for _ in 0..2 {
        let (ri_st, _, ri_body) = console_req(
            &h.app,
            Method::POST,
            &format!("/console/api/admin/codes/invites/{inv_to_revoke}/revoke"),
            &h.admin_cookie,
            &h.admin_csrf,
            None,
        )
        .await;
        assert_eq!(ri_st, StatusCode::OK);
        assert!(ri_body["code"]["revokedAtMs"].as_i64().is_some());

        let (rr_st, _, rr_body) = console_req(
            &h.app,
            Method::POST,
            &format!("/console/api/admin/codes/redemptions/{rdm_to_revoke}/revoke"),
            &h.admin_cookie,
            &h.admin_csrf,
            None,
        )
        .await;
        assert_eq!(rr_st, StatusCode::OK);
        assert!(rr_body["code"]["revokedAtMs"].as_i64().is_some());
    }

    // 2. Attempting to register with revoked invite OR redeem revoked voucher returns 400 CODE_INVALID
    let reg_revoked = h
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
                        "email": "blocked@pilot.local",
                        "displayName": "Blocked",
                        "password": "StrongTenantPass#2026",
                        "inviteCode": inv_to_revoke
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_revoked.status(), StatusCode::BAD_REQUEST);
    let reg_err: Value =
        serde_json::from_slice(&reg_revoked.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(reg_err["error"]["code"], "CODE_INVALID");

    let (rdm_rev_st, _, rdm_rev_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/wallet/redeem",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({ "code": rdm_to_revoke })),
    )
    .await;
    assert_eq!(rdm_rev_st, StatusCode::BAD_REQUEST);
    assert_eq!(rdm_rev_body["error"]["code"], "CODE_INVALID");

    // 3. Consume `inv_to_use` and `rdm_to_use`, then verify revoking used codes returns 409 CONFLICT_ALREADY_USED!
    let reg_ok = h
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
                        "email": "used@pilot.local",
                        "displayName": "Used Invite User",
                        "password": "StrongTenantPass#2026",
                        "inviteCode": inv_to_use
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_ok.status(), StatusCode::CREATED);

    let (use_rdm_st, _, _) = console_req(
        &h.app,
        Method::POST,
        "/console/api/wallet/redeem",
        &h.demo_cookie,
        &h.demo_csrf,
        Some(json!({ "code": rdm_to_use })),
    )
    .await;
    assert_eq!(use_rdm_st, StatusCode::OK);

    let (rev_used_inv_st, _, rev_used_inv_body) = console_req(
        &h.app,
        Method::POST,
        &format!("/console/api/admin/codes/invites/{inv_to_use}/revoke"),
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(rev_used_inv_st, StatusCode::CONFLICT);
    assert_eq!(rev_used_inv_body["error"]["code"], "CONFLICT_ALREADY_USED");

    let (rev_used_rdm_st, _, rev_used_rdm_body) = console_req(
        &h.app,
        Method::POST,
        &format!("/console/api/admin/codes/redemptions/{rdm_to_use}/revoke"),
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(rev_used_rdm_st, StatusCode::CONFLICT);
    assert_eq!(rev_used_rdm_body["error"]["code"], "CONFLICT_ALREADY_USED");

    // 4. Bounded GET /admin/tenants?limit=2 returns <= 2 rows per list while summary holds exact global totals!
    let (list_st, _, list_body) = console_req(
        &h.app,
        Method::GET,
        "/console/api/admin/tenants?limit=2",
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(list_st, StatusCode::OK);
    assert_eq!(list_body["users"].as_array().unwrap().len(), 2);
    assert_eq!(list_body["inviteCodes"].as_array().unwrap().len(), 2);
    assert_eq!(list_body["redemptionCodes"].as_array().unwrap().len(), 2);

    // Global totals: 3 users (admin + demo + used@pilot.local), 4 invites (INV-PILOT-2026 + 3 issued; 1 revoked + 1 used = 2 unused),
    // 3 redemptions (1 revoked + 1 redeemed = 1 unredeemed = $5.00)
    assert_eq!(list_body["summary"]["totalUsers"], 3);
    assert_eq!(list_body["summary"]["activeUsers"], 3);
    assert_eq!(list_body["summary"]["totalInvites"], 4);
    assert_eq!(list_body["summary"]["unusedInvites"], 2);
    assert_eq!(list_body["summary"]["totalRedemptions"], 3);
    assert_eq!(
        list_body["summary"]["unredeemedTotalNanoUsd"],
        5 * NANO_PER_USD
    );

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn channel_protocol_proxy_toggle_and_connectivity_probe_work_for_openai_anthropic_mock_and_404()
 {
    let anthropic_probe_hits = Arc::new(AtomicUsize::new(0));
    let anthropic_hits_srv = Arc::clone(&anthropic_probe_hits);

    let upstream_srv = Router::new()
        .route(
            "/openai-ok/v1/models",
            get(|headers: HeaderMap| async move {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if auth != "Bearer sk-openai-probe-secret-1111" {
                    return (
                        StatusCode::UNAUTHORIZED,
                        axum::Json(json!({ "error": { "message": "bad bearer" } })),
                    )
                        .into_response();
                }
                axum::Json(json!({
                    "object": "list",
                    "data": [
                        { "id": "gpt-5.4", "object": "model" },
                        { "id": "gpt-4o-mini", "object": "model" }
                    ]
                }))
                .into_response()
            }),
        )
        .route(
            "/anthropic-root/v1/models",
            get(move |headers: HeaderMap| {
                let hits = Arc::clone(&anthropic_hits_srv);
                async move {
                    let api_key = headers
                        .get("x-api-key")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    let ver = headers
                        .get("anthropic-version")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("");
                    if api_key == "sk-ant-probe-secret-2222" && ver == "2023-06-01" {
                        hits.fetch_add(1, Ordering::SeqCst);
                    }
                    axum::Json(json!({
                        "data": [
                            { "id": "claude-sonnet-4-6", "type": "model" },
                            { "id": "claude-3-7-sonnet", "type": "model" }
                        ]
                    }))
                }
            }),
        )
        .route(
            "/missing-v1/models",
            get(|| async {
                (
                    StatusCode::NOT_FOUND,
                    axum::Json(json!({
                        "error": { "message": "404 route missing for sk-leak-404-secret-9999" }
                    })),
                )
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let srv_task = tokio::spawn(async move {
        let _ = axum::serve(listener, upstream_srv).await;
    });

    let dir = TempDir::new().unwrap();
    let h = spawn_stage2_harness(&dir, "channel_probe_ops", true).await;

    // 1. Probe seeded mock:// channel -> ok: true with discovered models
    let (mock_test_st, _, mock_test_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/admin/channels/ch_dev_mock/test",
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(mock_test_st, StatusCode::OK);
    assert_eq!(mock_test_body["ok"], true);
    assert_eq!(mock_test_body["statusCode"], 200);
    assert!(
        !mock_test_body["discoveredModels"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // 2. Create OpenAI channel with useOutboundProxy=false and probe it
    let (oa_ch_st, _, oa_ch_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "OpenAI Direct Probe",
            "baseUrl": format!("http://127.0.0.1:{port}/openai-ok/v1"),
            "upstreamProtocol": "openai",
            "useOutboundProxy": false,
            "priority": 1,
            "weight": 100,
            "initialKeys": [{ "label": "oa1", "secret": "sk-openai-probe-secret-1111" }]
        })),
    )
    .await;
    assert_eq!(oa_ch_st, StatusCode::CREATED);
    assert_eq!(oa_ch_body["channel"]["upstreamProtocol"], "openai");
    assert_eq!(oa_ch_body["channel"]["useOutboundProxy"], false);
    let oa_id = oa_ch_body["channel"]["id"].as_str().unwrap();

    let (oa_probe_st, _, oa_probe_body) = console_req(
        &h.app,
        Method::POST,
        &format!("/console/api/admin/channels/{oa_id}/test"),
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({})),
    )
    .await;
    assert_eq!(oa_probe_st, StatusCode::OK);
    assert_eq!(oa_probe_body["ok"], true);
    assert_eq!(
        oa_probe_body["discoveredModels"],
        json!(["gpt-5.4", "gpt-4o-mini"])
    );

    // 3. Create Anthropic channel (base URL WITHOUT /v1) -> probe automatically appends /v1/models + x-api-key + anthropic-version!
    let (ant_ch_st, _, ant_ch_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Anthropic Native",
            "baseUrl": format!("http://127.0.0.1:{port}/anthropic-root"),
            "upstreamProtocol": "anthropic",
            "useOutboundProxy": true,
            "priority": 1,
            "weight": 100,
            "initialKeys": [{ "label": "ant1", "secret": "sk-ant-probe-secret-2222" }]
        })),
    )
    .await;
    assert_eq!(ant_ch_st, StatusCode::CREATED);
    assert_eq!(ant_ch_body["channel"]["upstreamProtocol"], "anthropic");
    assert_eq!(ant_ch_body["channel"]["useOutboundProxy"], true);
    let ant_id = ant_ch_body["channel"]["id"].as_str().unwrap();

    let (ant_probe_st, _, ant_probe_body) = console_req(
        &h.app,
        Method::POST,
        &format!("/console/api/admin/channels/{ant_id}/test"),
        &h.admin_cookie,
        &h.admin_csrf,
        None,
    )
    .await;
    assert_eq!(ant_probe_st, StatusCode::OK);
    assert_eq!(ant_probe_body["ok"], true);
    assert_eq!(anthropic_probe_hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        ant_probe_body["discoveredModels"],
        json!(["claude-sonnet-4-6", "claude-3-7-sonnet"])
    );

    // 4. Probe 404 channel -> returns 200 OK with ok: false, statusCode: 404, /v1 hint, redacted secret, and ZERO key cooldown!
    let (nf_ch_st, _, nf_ch_body) = console_req(
        &h.app,
        Method::POST,
        "/console/api/admin/channels",
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({
            "name": "Missing V1 Channel",
            "baseUrl": format!("http://127.0.0.1:{port}/missing-v1"),
            "priority": 2,
            "weight": 100,
            "initialKeys": [{ "label": "nf1", "secret": "sk-leak-404-secret-9999" }]
        })),
    )
    .await;
    assert_eq!(nf_ch_st, StatusCode::CREATED);
    let nf_id = nf_ch_body["channel"]["id"].as_str().unwrap();
    let nf_key_id = nf_ch_body["channel"]["keys"][0]["id"].as_str().unwrap();

    let (nf_probe_st, _, nf_probe_body) = console_req(
        &h.app,
        Method::POST,
        &format!("/console/api/admin/channels/{nf_id}/test"),
        &h.admin_cookie,
        &h.admin_csrf,
        Some(json!({ "keyId": nf_key_id })),
    )
    .await;
    assert_eq!(nf_probe_st, StatusCode::OK);
    assert_eq!(nf_probe_body["ok"], false);
    assert_eq!(nf_probe_body["statusCode"], 404);
    let msg = nf_probe_body["message"].as_str().unwrap();
    assert!(
        msg.contains("/v1"),
        "expected /v1 hint in 404 probe message: {msg}"
    );
    assert!(!msg.contains("sk-leak-404-secret-9999"));

    let nf_cooldown: Option<i64> =
        sqlx::query_scalar("SELECT cooldown_until_ms FROM channel_keys WHERE id = ?")
            .bind(nf_key_id)
            .fetch_one(&h.state.db.reader)
            .await
            .unwrap();
    assert!(nf_cooldown.is_none());

    srv_task.abort();
    h.state.db.shutdown().await.unwrap();
}
