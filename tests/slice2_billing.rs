#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::shared::config::AppConfig;
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::error::now_ms;
use pilot_gate::shared::money::NANO_PER_USD;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

struct SessionCredentials {
    user_id: String,
    cookie_pair: String,
    csrf_token: String,
}

async fn setup_dev_app(dir: &TempDir) -> (AppState, Router) {
    let db_path = dir.path().join("slice2_billing.db");
    let db_url = format!(
        "sqlite://{}?mode=rwc",
        db_path.to_string_lossy().replace('\\', "/")
    );
    let config = AppConfig::parse_from([
        "pilot-gate",
        "--dev",
        "--database-url",
        &db_url,
        "--admin-path",
        "/console/",
    ])
    .unwrap();
    let db = DbPools::connect(&config.database_url).await.unwrap();
    db.run_migrations().await.unwrap();
    ensure_bootstrap_accounts(&config, &db).await.unwrap();

    let state = AppState::new(config, db).expect("build AppState");
    let app = build_app(state.clone()).unwrap();
    (state, app)
}

fn extract_cookie_pair(set_cookie_header: &str) -> String {
    set_cookie_header
        .split(';')
        .next()
        .unwrap()
        .trim()
        .to_string()
}

async fn login_as(app: &Router, email: &str, password: &str) -> SessionCredentials {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": email, "password": password }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie_pair = extract_cookie_pair(
        resp.headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    SessionCredentials {
        user_id: body["session"]["userId"].as_str().unwrap().to_string(),
        cookie_pair,
        csrf_token: body["session"]["csrfToken"].as_str().unwrap().to_string(),
    }
}

#[tokio::test]
async fn sixteen_concurrent_redemptions_allow_strictly_one_200_and_fifteen_409_without_double_spend()
 {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;

    let admin = login_as(&app, "admin@pilot.local", "pilot-admin-dev").await;
    let tenant = login_as(&app, "demo@pilot.local", "pilot-user-dev").await;

    // Issue a single $10.00 redemption code via admin endpoint
    let face_value = 10 * NANO_PER_USD;
    let create_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/admin/codes/redemptions")
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "count": 1,
                        "amountNanoUsd": face_value,
                        "batchTag": "concurrency-race-16",
                        "expiresInDays": 7
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let create_body: Value =
        serde_json::from_slice(&create_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let issued_code = create_body["codes"][0]["code"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(issued_code.starts_with("RDM-"));
    assert_eq!(issued_code.len(), 13);

    // Fire 16 concurrent tasks racing to redeem the exact same code
    let barrier = Arc::new(tokio::sync::Barrier::new(16));
    let mut handles = Vec::with_capacity(16);
    for idx in 0..16_usize {
        let app_clone = app.clone();
        let barrier_clone = barrier.clone();
        let cookie = tenant.cookie_pair.clone();
        let csrf = tenant.csrf_token.clone();
        // Mix lowercase and whitespace to verify normalization inside concurrent paths
        let raw_code = if idx % 2 == 0 {
            format!("  {} \n", issued_code.to_ascii_lowercase())
        } else {
            issued_code.clone()
        };

        handles.push(tokio::spawn(async move {
            barrier_clone.wait().await;
            let resp = app_clone
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/console/api/wallet/redeem")
                        .header(header::COOKIE, &cookie)
                        .header("x-csrf-token", &csrf)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(json!({ "code": raw_code }).to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            (status, body)
        }));
    }

    let mut winners = Vec::new();
    let mut conflict_count = 0_usize;
    for handle in handles {
        let (status, body) = handle.await.unwrap();
        if status == StatusCode::OK {
            winners.push(body);
        } else {
            assert_eq!(
                status,
                StatusCode::CONFLICT,
                "expected 409 CONFLICT_ALREADY_USED for losing racer, got {status}: {body}"
            );
            assert_eq!(body["error"]["code"], "CONFLICT_ALREADY_USED");
            conflict_count += 1;
        }
    }

    assert_eq!(winners.len(), 1, "strictly 1 racer may win redemption");
    assert_eq!(
        conflict_count, 15,
        "all other 15 racers must return 409 CONFLICT_ALREADY_USED"
    );

    // Demo tenant starts at $25.00 in --dev bootstrap + $10.00 redeemed = $35.00
    let expected_balance = 35 * NANO_PER_USD;
    let win_body = &winners[0];
    assert_eq!(win_body["redeemedNanoUsd"], face_value);
    assert_eq!(win_body["balanceNanoUsd"], expected_balance);
    assert_eq!(win_body["ledgerItem"]["kind"], "redeem");
    assert_eq!(win_body["ledgerItem"]["deltaNanoUsd"], face_value);
    assert_eq!(
        win_body["ledgerItem"]["balanceAfterNanoUsd"],
        expected_balance
    );
    assert_eq!(win_body["ledgerItem"]["refId"], issued_code);

    // Verify SQLite balance & ledger row count strictly increased once
    let db_balance: i64 = sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
        .bind(&tenant.user_id)
        .fetch_one(&state.db.reader)
        .await
        .unwrap();
    assert_eq!(db_balance, expected_balance);

    let ledger_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM wallet_ledger WHERE user_id = ? AND kind = 'redeem'",
    )
    .bind(&tenant.user_id)
    .fetch_one(&state.db.reader)
    .await
    .unwrap();
    assert_eq!(ledger_count, 1);

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn redeem_and_wallet_overview_enforce_csrf_auth_invalid_expired_codes_and_14d_buckets() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;

    // Unauthenticated GET /wallet/overview -> 401 SESSION_EXPIRED
    let unauth_overview = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/wallet/overview")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_overview.status(), StatusCode::UNAUTHORIZED);

    let admin = login_as(&app, "admin@pilot.local", "pilot-admin-dev").await;
    let tenant = login_as(&app, "demo@pilot.local", "pilot-user-dev").await;

    // Missing or wrong X-CSRF-Token on POST /wallet/redeem MUST return 403 CSRF_VALIDATION_FAILED
    for maybe_csrf in [None, Some("forged-csrf-token")] {
        let mut req_builder = Request::builder()
            .method(Method::POST)
            .uri("/console/api/wallet/redeem")
            .header(header::COOKIE, &tenant.cookie_pair)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(tok) = maybe_csrf {
            req_builder = req_builder.header("x-csrf-token", tok);
        }
        let resp = app
            .clone()
            .oneshot(
                req_builder
                    .body(Body::from(r#"{"code":"RDM-XXXX-YYYY"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let body: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["error"]["code"], "CSRF_VALIDATION_FAILED");
    }

    // Seed an expired redemption code directly in DB
    sqlx::query(
        "INSERT INTO redemption_codes (code, amount_nano_usd, batch_tag, created_by, expires_at_ms, created_at_ms)
         VALUES ('RDM-EXPD-2026', 5000000000, 'expired-batch', ?, 1000, 500)",
    )
    .bind(&admin.user_id)
    .execute(&state.db.writer)
    .await
    .unwrap();

    // Nonexistent, empty, and expired codes all return 400 CODE_INVALID
    for bad_code in ["RDM-NOPE-9999", "   ", "RDM-EXPD-2026"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/console/api/wallet/redeem")
                    .header(header::COOKIE, &tenant.cookie_pair)
                    .header("x-csrf-token", &tenant.csrf_token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(json!({ "code": bad_code }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::BAD_REQUEST,
            "expected 400 for code '{bad_code}'"
        );
        let body: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(body["error"]["code"], "CODE_INVALID");
    }

    // Issue & redeem a valid $5.00 code, adjust balance by +$2.00, and insert usage_logs
    let create_rdm = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/admin/codes/redemptions")
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "count": 1, "amountNanoUsd": 5 * NANO_PER_USD, "batchTag": "promo" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let create_rdm_json: Value =
        serde_json::from_slice(&create_rdm.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let valid_code = create_rdm_json["codes"][0]["code"]
        .as_str()
        .unwrap()
        .to_string();

    let redeem_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/wallet/redeem")
                .header(header::COOKIE, &tenant.cookie_pair)
                .header("x-csrf-token", &tenant.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "code": valid_code }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(redeem_ok.status(), StatusCode::OK);

    let adjust_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(format!(
                    "/console/api/admin/tenants/users/{}/adjust-balance",
                    tenant.user_id
                ))
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "deltaNanoUsd": 2 * NANO_PER_USD, "note": "SLA credit" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(adjust_ok.status(), StatusCode::OK);

    let now = now_ms();
    sqlx::query(
        "INSERT INTO usage_logs (id, request_id, user_id, virtual_key_mask, model, status_code, cost_nano_usd, duration_ms, created_at_ms)
         VALUES ('ulg_ok', 'req_1', ?, 'sk-pilot-aaaa...bbbb', 'gpt-4o-mini', 200, 125000, 90, ?),
                ('ulg_err', 'req_2', ?, 'sk-pilot-aaaa...bbbb', 'gpt-4o-mini', 502, 0, 40, ?)",
    )
    .bind(&tenant.user_id)
    .bind(now - 1_000)
    .bind(&tenant.user_id)
    .bind(now - 500)
    .execute(&state.db.writer)
    .await
    .unwrap();

    // GET /console/api/wallet/overview
    let overview_resp = app
        .oneshot(
            Request::builder()
                .uri("/console/api/wallet/overview")
                .header(header::COOKIE, &tenant.cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(overview_resp.status(), StatusCode::OK);
    let overview_json: Value = serde_json::from_slice(
        &overview_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();

    // $25 initial + $5 redeem + $2 admin_adjust = $32
    assert_eq!(overview_json["balanceNanoUsd"], 32 * NANO_PER_USD);
    assert_eq!(overview_json["totalRedeemedNanoUsd"], 5 * NANO_PER_USD);
    assert_eq!(overview_json["spend24hNanoUsd"], 125_000);
    let buckets = overview_json["buckets"].as_array().unwrap();
    assert_eq!(buckets.len(), 14);
    assert_eq!(buckets[13]["spendNanoUsd"], 125_000);
    assert_eq!(buckets[13]["requests"], 2);
    assert_eq!(buckets[13]["failedRequests"], 1);

    let ledger = overview_json["ledger"].as_array().unwrap();
    assert_eq!(ledger.len(), 2);
    assert_eq!(ledger[0]["kind"], "admin_adjust");
    assert_eq!(ledger[0]["note"], "SLA credit");
    assert_eq!(ledger[1]["kind"], "redeem");

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn admin_tenants_governance_enforces_rbac_csrf_active_keys_count_and_self_disable_guard() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;

    let admin = login_as(&app, "admin@pilot.local", "pilot-admin-dev").await;
    let tenant = login_as(&app, "demo@pilot.local", "pilot-user-dev").await;

    // 1. Standard tenant MUST receive 403 FORBIDDEN on all /admin/* Slice 2 endpoints
    for (method, uri, payload) in [
        (Method::GET, "/console/api/admin/tenants".to_string(), None),
        (
            Method::POST,
            format!(
                "/console/api/admin/tenants/users/{}/adjust-balance",
                tenant.user_id
            ),
            Some(json!({ "deltaNanoUsd": 1000, "note": "hack" })),
        ),
        (
            Method::PATCH,
            format!("/console/api/admin/tenants/users/{}/status", admin.user_id),
            Some(json!({ "status": "disabled" })),
        ),
        (
            Method::POST,
            "/console/api/admin/codes/invites".to_string(),
            Some(json!({ "count": 1 })),
        ),
        (
            Method::POST,
            "/console/api/admin/codes/redemptions".to_string(),
            Some(json!({ "count": 1, "amountNanoUsd": 1000 })),
        ),
    ] {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::COOKIE, &tenant.cookie_pair)
            .header("x-csrf-token", &tenant.csrf_token);
        let body = if let Some(p) = payload {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(p.to_string())
        } else {
            Body::empty()
        };
        let resp = app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let json_body: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(json_body["error"]["code"], "FORBIDDEN");
    }

    // 2. Admin write endpoints without X-CSRF-Token MUST return 403 CSRF_VALIDATION_FAILED
    for (method, uri, payload) in [
        (
            Method::POST,
            format!(
                "/console/api/admin/tenants/users/{}/adjust-balance",
                tenant.user_id
            ),
            json!({ "deltaNanoUsd": 1000, "note": "missing csrf" }),
        ),
        (
            Method::PATCH,
            format!("/console/api/admin/tenants/users/{}/status", tenant.user_id),
            json!({ "status": "disabled" }),
        ),
        (
            Method::POST,
            "/console/api/admin/codes/invites".to_string(),
            json!({ "count": 1 }),
        ),
        (
            Method::POST,
            "/console/api/admin/codes/redemptions".to_string(),
            json!({ "count": 1, "amountNanoUsd": 1000 }),
        ),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::COOKIE, &admin.cookie_pair)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let json_body: Value =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert_eq!(json_body["error"]["code"], "CSRF_VALIDATION_FAILED");
    }

    // 3. Seed virtual keys for demo tenant (2 active + 1 disabled) to verify activeKeysCount
    let now = now_ms();
    sqlx::query(
        "INSERT INTO virtual_keys (id, user_id, name, key_hash, key_mask, enabled, expires_at_ms, created_at_ms, updated_at_ms)
         VALUES ('vk_t1', ?, 'Active 1', 'hash_t1', 'sk-pilot-1111...1111', 1, NULL, ?, ?),
                ('vk_t2', ?, 'Active 2', 'hash_t2', 'sk-pilot-2222...2222', 1, ?, ?, ?),
                ('vk_t3', ?, 'Disabled', 'hash_t3', 'sk-pilot-3333...3333', 0, NULL, ?, ?)",
    )
    .bind(&tenant.user_id)
    .bind(now)
    .bind(now)
    .bind(&tenant.user_id)
    .bind(now + 3_600_000)
    .bind(now)
    .bind(now)
    .bind(&tenant.user_id)
    .bind(now)
    .bind(now)
    .execute(&state.db.writer)
    .await
    .unwrap();

    // 4. Issue batch invites (201) & batch redemptions (201), then verify GET /admin/tenants
    let invites_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/admin/codes/invites")
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "count": 3, "note": "Partner wave", "expiresInDays": 14 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(invites_resp.status(), StatusCode::CREATED);
    let invites_json: Value =
        serde_json::from_slice(&invites_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(invites_json["codes"].as_array().unwrap().len(), 3);

    let rdm_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/admin/codes/redemptions")
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "count": 2,
                        "amountNanoUsd": NANO_PER_USD,
                        "batchTag": "hackathon",
                        "expiresInDays": 30
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(rdm_resp.status(), StatusCode::CREATED);
    let rdm_json: Value =
        serde_json::from_slice(&rdm_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(rdm_json["codes"].as_array().unwrap().len(), 2);

    let tenants_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/admin/tenants")
                .header(header::COOKIE, &admin.cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tenants_resp.status(), StatusCode::OK);
    let tenants_json: Value =
        serde_json::from_slice(&tenants_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let demo_dto = tenants_json["users"]
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["id"] == tenant.user_id)
        .unwrap();
    assert_eq!(demo_dto["activeKeysCount"], 2);
    assert!(tenants_json["inviteCodes"].as_array().unwrap().len() >= 4); // 1 dev seed + 3 issued
    assert_eq!(tenants_json["redemptionCodes"].as_array().unwrap().len(), 2);

    // 5. Adjust balance validation errors (delta == 0, empty note) & 404 on unknown user
    for bad_adj in [
        json!({ "deltaNanoUsd": 0, "note": "zero" }),
        json!({ "deltaNanoUsd": 500, "note": "   " }),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!(
                        "/console/api/admin/tenants/users/{}/adjust-balance",
                        tenant.user_id
                    ))
                    .header(header::COOKIE, &admin.cookie_pair)
                    .header("x-csrf-token", &admin.csrf_token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bad_adj.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    let missing_user_adj = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/admin/tenants/users/usr_nonexistent/adjust-balance")
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "deltaNanoUsd": 500, "note": "test" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_user_adj.status(), StatusCode::NOT_FOUND);

    // 6. Admin self-disable MUST fail with 400 VALIDATION_FAILED
    let self_disable = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!(
                    "/console/api/admin/tenants/users/{}/status",
                    admin.user_id
                ))
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "status": "disabled" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(self_disable.status(), StatusCode::BAD_REQUEST);
    let self_dis_json: Value =
        serde_json::from_slice(&self_disable.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(self_dis_json["error"]["code"], "VALIDATION_FAILED");

    // 7. Disabling tenant returns updated AdminUserDto (preserving activeKeysCount) & revokes session
    let disable_tenant = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PATCH)
                .uri(format!(
                    "/console/api/admin/tenants/users/{}/status",
                    tenant.user_id
                ))
                .header(header::COOKIE, &admin.cookie_pair)
                .header("x-csrf-token", &admin.csrf_token)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(json!({ "status": "disabled" }).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disable_tenant.status(), StatusCode::OK);
    let disable_json: Value = serde_json::from_slice(
        &disable_tenant
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(disable_json["user"]["status"], "disabled");
    assert_eq!(disable_json["user"]["activeKeysCount"], 2);

    let revoked_check = app
        .oneshot(
            Request::builder()
                .uri("/console/api/wallet/overview")
                .header(header::COOKIE, &tenant.cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_check.status(), StatusCode::UNAUTHORIZED);

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn w3_wallet_redeem_rate_limits_repeated_invalid_voucher_guesses() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;
    let tenant = login_as(&app, "demo@pilot.local", "pilot-user-dev").await;

    for attempt in 1..=11 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/console/api/wallet/redeem")
                    .header(header::COOKIE, &tenant.cookie_pair)
                    .header("x-csrf-token", &tenant.csrf_token)
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "code": format!("RDM-BAD{attempt:02}-9999") }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        if attempt <= 10 {
            assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        } else {
            assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
            assert!(resp.headers().get(header::RETRY_AFTER).is_some());
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["error"]["code"], "RATE_LIMITED");
        }
    }

    state.db.shutdown().await.unwrap();
}
