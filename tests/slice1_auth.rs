#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::get;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::{AdminUser, ensure_bootstrap_accounts};
use pilot_gate::shared::config::AppConfig;
use pilot_gate::shared::crypto;
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::error::now_ms;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

async fn setup_dev_app(dir: &TempDir) -> (AppState, Router) {
    let db_path = dir.path().join("slice1_auth.db");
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

#[tokio::test]
async fn bootstrap_requires_auth_and_login_sets_scoped_cookie_with_full_1rtt_summary() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;

    // 1. Unauthenticated GET /console/api/bootstrap -> 401 SESSION_EXPIRED + clear cookie
    let unauth_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/bootstrap")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);
    let clear_hdr = unauth_resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(clear_hdr.contains("pilot_session="));
    assert!(clear_hdr.contains("Path=/console"));
    assert!(clear_hdr.contains("Max-Age=0"));
    assert!(clear_hdr.contains("HttpOnly"));
    assert!(clear_hdr.contains("SameSite=Lax"));

    let unauth_bytes = unauth_resp.into_body().collect().await.unwrap().to_bytes();
    let unauth_json: Value = serde_json::from_slice(&unauth_bytes).unwrap();
    assert_eq!(unauth_json["error"]["code"], "SESSION_EXPIRED");

    // 2. Wrong password & unknown email BOTH return 401 INVALID_CREDENTIALS with identical message
    let mut login_err_messages = Vec::new();
    for (email, password) in [
        ("admin@pilot.local", "wrong-password-123"),
        ("nonexistent@pilot.local", "wrong-password-123"),
    ] {
        let bad_resp = app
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
        assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);
        let bytes = bad_resp.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["code"], "INVALID_CREDENTIALS");
        login_err_messages.push(body["error"]["message"].as_str().unwrap().to_string());
    }
    assert_eq!(login_err_messages[0], login_err_messages[1]);

    // 3. Valid admin login returns 200 BootstrapResponse + scoped HttpOnly cookie
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .body(Body::from(
                    json!({
                        "email": "  ADMIN@pilot.local ",
                        "password": "pilot-admin-dev"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    assert_eq!(
        login_resp.headers().get("cache-control").unwrap(),
        "no-store"
    );
    assert_eq!(
        login_resp.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );

    let set_cookie = login_resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    assert!(set_cookie.contains("Path=/console"));
    assert!(set_cookie.contains("Max-Age=604800"));
    assert!(!set_cookie.contains("Secure"));

    let cookie_pair = extract_cookie_pair(&set_cookie);
    let raw_token = cookie_pair.strip_prefix("pilot_session=").unwrap();

    // Verify DB stores SHA-256 hex of raw token, never raw token plaintext
    let raw_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE id = ?")
        .bind(raw_token)
        .fetch_one(&state.db.reader)
        .await
        .unwrap();
    assert_eq!(raw_count, 0);
    let hashed_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sessions WHERE id = ?")
        .bind(crypto::sha256_hex(raw_token))
        .fetch_one(&state.db.reader)
        .await
        .unwrap();
    assert_eq!(hashed_count, 1);

    let login_bytes = login_resp.into_body().collect().await.unwrap().to_bytes();
    let login_json: Value = serde_json::from_slice(&login_bytes).unwrap();
    let admin_id = login_json["session"]["userId"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(login_json["session"]["email"], "admin@pilot.local");
    assert_eq!(login_json["session"]["role"], "admin");
    assert!(
        !login_json["session"]["csrfToken"]
            .as_str()
            .unwrap()
            .is_empty()
    );

    // 4. Seed cross-slice tables (virtual_keys, channels, channel_keys, model_pricings, usage_logs)
    let now = now_ms();
    sqlx::query(
        "INSERT INTO virtual_keys (id, user_id, name, key_hash, key_mask, enabled, created_at_ms, updated_at_ms)
         VALUES ('vk_1', ?, 'CLI Key', 'hash_vk_1', 'sk-pilot-1234...5678', 1, ?, ?)",
    )
    .bind(&admin_id)
    .bind(now)
    .bind(now)
    .execute(&state.db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO channels (id, name, base_url, priority, weight, enabled, timeout_ms, created_at_ms, updated_at_ms)
         VALUES ('ch_1', 'Primary', 'https://api.openai.com/v1', 1, 100, 1, 30000, ?, ?)",
    )
    .bind(now)
    .bind(now)
    .execute(&state.db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO channel_keys (id, channel_id, label, key_ciphertext, key_mask, enabled, created_at_ms)
         VALUES ('ck_1', 'ch_1', 'Pool A', X'010203', 'sk-proj...9999', 1, ?)",
    )
    .bind(now)
    .execute(&state.db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO model_pricings (model_id, display_name, input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms)
         VALUES ('gpt-4o-mini', 'GPT-4o Mini', 150000000, 600000000, 1, ?)",
    )
    .bind(now)
    .execute(&state.db.writer)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO usage_logs (id, request_id, user_id, virtual_key_mask, model, status_code, cost_nano_usd, duration_ms, created_at_ms)
         VALUES ('ulg_1', 'req_demo', ?, 'sk-pilot-1234...5678', 'gpt-4o-mini', 200, 45600, 320, ?)",
    )
    .bind(&admin_id)
    .bind(now)
    .execute(&state.db.writer)
    .await
    .unwrap();

    // 5. GET /console/api/bootstrap aggregates 1-RTT state accurately
    let boot_resp = app
        .oneshot(
            Request::builder()
                .uri("/console/api/bootstrap")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(boot_resp.status(), StatusCode::OK);
    let boot_bytes = boot_resp.into_body().collect().await.unwrap().to_bytes();
    let boot_json: Value = serde_json::from_slice(&boot_bytes).unwrap();

    assert_eq!(boot_json["summary"]["todaySpendNanoUsd"], 45_600);
    assert_eq!(boot_json["summary"]["todayRequests"], 1);
    assert_eq!(boot_json["summary"]["activeKeysCount"], 1);
    assert_eq!(boot_json["summary"]["healthyChannelsCount"], 1);
    assert_eq!(boot_json["availableModels"][0]["modelId"], "gpt-4o-mini");
    assert_eq!(
        boot_json["availableModels"][0]["inputNanoPer1m"],
        150_000_000
    );
    assert_eq!(
        boot_json["availableModels"][0]["outputNanoPer1m"],
        600_000_000
    );

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn concurrent_invite_registration_allows_at_most_one_winner_and_rejects_invalid_or_duplicate()
{
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;

    // Duplicate email with valid invite code MUST return 409 CONFLICT_ALREADY_USED and NOT burn the code
    let dup_email_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/register")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "demo@pilot.local",
                        "displayName": "Dup User",
                        "password": "valid-password-123",
                        "inviteCode": "INV-PILOT-2026"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dup_email_resp.status(), StatusCode::CONFLICT);
    let dup_bytes = dup_email_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let dup_json: Value = serde_json::from_slice(&dup_bytes).unwrap();
    assert_eq!(dup_json["error"]["code"], "CONFLICT_ALREADY_USED");

    // Nonexistent & expired invite codes return 400 CODE_INVALID
    let admin_id: String =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'admin@pilot.local'")
            .fetch_one(&state.db.reader)
            .await
            .unwrap();
    sqlx::query(
        "INSERT INTO invite_codes (code, note, created_by, expires_at_ms, created_at_ms)
         VALUES ('INV-EXPD-0001', 'expired', ?, 1000, 500)",
    )
    .bind(&admin_id)
    .execute(&state.db.writer)
    .await
    .unwrap();

    for bad_code in ["INV-NOPE-9999", "INV-EXPD-0001"] {
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/console/api/auth/register")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "email": "fresh@pilot.local",
                            "displayName": "Fresh User",
                            "password": "valid-password-123",
                            "inviteCode": bad_code
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);
        let bad_bytes = bad_resp.into_body().collect().await.unwrap().to_bytes();
        let bad_json: Value = serde_json::from_slice(&bad_bytes).unwrap();
        assert_eq!(bad_json["error"]["code"], "CODE_INVALID");
    }

    // 12 concurrent racers from distinct client IPs competing for the single one-time
    // `INV-PILOT-2026` invite code (isolates invite atomicity from single-IP REGISTER_IP_RPM=10)
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(12));
    let mut handles = Vec::new();
    for idx in 0_u8..12_u8 {
        let app_clone = app.clone();
        let barrier_clone = barrier.clone();
        let peer = ConnectInfo(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(198, 51, 100, 10 + idx)),
            50_000 + u16::from(idx),
        ));
        handles.push(tokio::spawn(async move {
            barrier_clone.wait().await;
            let resp = app_clone
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/console/api/auth/register")
                        .extension(peer)
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({
                                "email": format!("racer_{idx}@pilot.local"),
                                "displayName": format!("Racer {idx}"),
                                "password": "racer-password-2026",
                                "inviteCode": " inv-pilot-2026 "
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let set_cookie = resp
                .headers()
                .get(header::SET_COOKIE)
                .and_then(|v| v.to_str().ok())
                .map(String::from);
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            (status, set_cookie, body)
        }));
    }

    let mut winners = Vec::new();
    let mut losers = 0_usize;
    for handle in handles {
        let (status, set_cookie, body) = handle.await.unwrap();
        if status == StatusCode::CREATED {
            assert!(set_cookie.unwrap().contains("Path=/console"));
            assert_eq!(body["session"]["role"], "user");
            winners.push(body["session"]["userId"].as_str().unwrap().to_string());
        } else {
            assert_eq!(
                status,
                StatusCode::BAD_REQUEST,
                "unexpected status {status}: {body}"
            );
            assert_eq!(body["error"]["code"], "CODE_INVALID");
            losers += 1;
        }
    }

    assert_eq!(
        winners.len(),
        1,
        "strictly 1 racer may consume the invite code"
    );
    assert_eq!(losers, 11);

    let used_by: Option<String> =
        sqlx::query_scalar("SELECT used_by FROM invite_codes WHERE code = 'INV-PILOT-2026'")
            .fetch_one(&state.db.reader)
            .await
            .unwrap();
    assert_eq!(used_by.as_deref(), Some(winners[0].as_str()));

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn csrf_double_guard_blocks_forgery_and_logout_returns_204_zero_bytes_invalidating_cookie() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;

    // Cross-origin Origin header on /auth/login and /auth/register MUST return 403 CSRF_VALIDATION_FAILED
    for uri in ["/console/api/auth/login", "/console/api/auth/register"] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(uri)
                    .header(header::HOST, "127.0.0.1:8080")
                    .header(header::ORIGIN, "https://evil.attacker.example")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let json: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["error"]["code"], "CSRF_VALIDATION_FAILED");
    }

    // Login as demo user
    let login_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "demo@pilot.local",
                        "password": "pilot-user-dev"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let cookie_pair = extract_cookie_pair(
        login_resp
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let login_bytes = login_resp.into_body().collect().await.unwrap().to_bytes();
    let login_json: Value = serde_json::from_slice(&login_bytes).unwrap();
    let csrf_token = login_json["session"]["csrfToken"]
        .as_str()
        .unwrap()
        .to_string();

    // Logout without X-CSRF-Token -> 403 CSRF_VALIDATION_FAILED
    let missing_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/logout")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_csrf.status(), StatusCode::FORBIDDEN);
    let missing_bytes = missing_csrf.into_body().collect().await.unwrap().to_bytes();
    let missing_json: Value = serde_json::from_slice(&missing_bytes).unwrap();
    assert_eq!(missing_json["error"]["code"], "CSRF_VALIDATION_FAILED");

    // Logout with wrong X-CSRF-Token -> 403 CSRF_VALIDATION_FAILED
    let wrong_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/logout")
                .header(header::COOKIE, &cookie_pair)
                .header("x-csrf-token", "forged_csrf_token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_csrf.status(), StatusCode::FORBIDDEN);

    // Logout with valid X-CSRF-Token but mismatched Origin -> 403 CSRF_VALIDATION_FAILED
    let bad_origin = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/logout")
                .header(header::COOKIE, &cookie_pair)
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:5173")
                .header("x-csrf-token", &csrf_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

    // Valid logout -> strictly 204 No Content with 0 body bytes + Max-Age=0 clear cookie
    let ok_logout = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/logout")
                .header(header::COOKIE, &cookie_pair)
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header("x-csrf-token", &csrf_token)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_logout.status(), StatusCode::NO_CONTENT);
    let logout_set_cookie = ok_logout
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(logout_set_cookie.contains("Path=/console"));
    assert!(logout_set_cookie.contains("Max-Age=0"));
    let logout_bytes = ok_logout.into_body().collect().await.unwrap().to_bytes();
    assert!(
        logout_bytes.is_empty(),
        "204 response body must be strictly 0 bytes, got {} bytes",
        logout_bytes.len()
    );

    // Replaying the old cookie immediately yields 401 SESSION_EXPIRED
    let replay = app
        .oneshot(
            Request::builder()
                .uri("/console/api/bootstrap")
                .header(header::COOKIE, &cookie_pair)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(replay.status(), StatusCode::UNAUTHORIZED);
    let replay_bytes = replay.into_body().collect().await.unwrap().to_bytes();
    let replay_json: Value = serde_json::from_slice(&replay_bytes).unwrap();
    assert_eq!(replay_json["error"]["code"], "SESSION_EXPIRED");

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn admin_extractor_enforces_403_for_tenant_and_disabled_or_expired_sessions_clear_cookie() {
    let dir = TempDir::new().unwrap();
    let (state, base_app) = setup_dev_app(&dir).await;

    let probe_router = Router::new()
        .route(
            "/console/api/admin/probe",
            get(|AdminUser(admin): AdminUser| async move { admin.email })
                .post(|AdminUser(admin): AdminUser| async move { admin.user_id }),
        )
        .with_state(state.clone());
    let app = base_app.merge(probe_router);

    // Login as normal tenant (`demo@pilot.local`)
    let demo_login = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": "demo@pilot.local", "password": "pilot-user-dev" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let demo_cookie = extract_cookie_pair(
        demo_login
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );

    // Normal tenant hitting AdminUser endpoint -> 403 FORBIDDEN (must NOT clear session cookie)
    let forbidden_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/admin/probe")
                .header(header::COOKIE, &demo_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden_resp.status(), StatusCode::FORBIDDEN);
    assert!(forbidden_resp.headers().get(header::SET_COOKIE).is_none());
    let fb_bytes = forbidden_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let fb_json: Value = serde_json::from_slice(&fb_bytes).unwrap();
    assert_eq!(fb_json["error"]["code"], "FORBIDDEN");

    // Login as admin -> 200 OK on GET, 403 without CSRF on POST, 200 with CSRF on POST
    let admin_login = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": "admin@pilot.local", "password": "pilot-admin-dev" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let admin_cookie = extract_cookie_pair(
        admin_login
            .headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let admin_body: Value =
        serde_json::from_slice(&admin_login.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let admin_csrf = admin_body["session"]["csrfToken"]
        .as_str()
        .unwrap()
        .to_string();

    let admin_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/admin/probe")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(admin_get.status(), StatusCode::OK);

    let admin_post_no_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/admin/probe")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(admin_post_no_csrf.status(), StatusCode::FORBIDDEN);

    let admin_post_ok = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/admin/probe")
                .header(header::COOKIE, &admin_cookie)
                .header("x-csrf-token", &admin_csrf)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(admin_post_ok.status(), StatusCode::OK);

    // Expire admin session -> returns 401 SESSION_EXPIRED + Max-Age=0 clear cookie
    let admin_raw_tok = admin_cookie.strip_prefix("pilot_session=").unwrap();
    sqlx::query("UPDATE sessions SET expires_at_ms = 1 WHERE id = ?")
        .bind(crypto::sha256_hex(admin_raw_tok))
        .execute(&state.db.writer)
        .await
        .unwrap();

    let expired_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/admin/probe")
                .header(header::COOKIE, &admin_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(expired_resp.status(), StatusCode::UNAUTHORIZED);
    let exp_cookie = expired_resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(exp_cookie.contains("Max-Age=0"));
    assert!(exp_cookie.contains("Path=/console"));
    let exp_json: Value =
        serde_json::from_slice(&expired_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(exp_json["error"]["code"], "SESSION_EXPIRED");

    // Disable demo@pilot.local -> existing cookie returns 401 SESSION_EXPIRED + Max-Age=0 clear cookie
    sqlx::query("UPDATE users SET status = 'disabled' WHERE email = 'demo@pilot.local'")
        .execute(&state.db.writer)
        .await
        .unwrap();

    let disabled_boot = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/bootstrap")
                .header(header::COOKIE, &demo_cookie)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled_boot.status(), StatusCode::UNAUTHORIZED);
    let dis_cookie = disabled_boot
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(dis_cookie.contains("Max-Age=0"));
    assert!(dis_cookie.contains("Path=/console"));

    // Disabled user login with correct password -> 403 FORBIDDEN; wrong password -> 401 INVALID_CREDENTIALS
    let disabled_wrong_pw = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": "demo@pilot.local", "password": "wrong-password" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled_wrong_pw.status(), StatusCode::UNAUTHORIZED);

    let disabled_correct_pw = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": "demo@pilot.local", "password": "pilot-user-dev" })
                        .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(disabled_correct_pw.status(), StatusCode::FORBIDDEN);

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn production_bootstrap_and_custom_admin_path_sets_secure_cookie() {
    let dir = TempDir::new().unwrap();
    let db_path = dir.path().join("slice1_prod.db");
    let db_url = format!(
        "sqlite://{}?mode=rwc",
        db_path.to_string_lossy().replace('\\', "/")
    );
    let config = AppConfig::parse_from([
        "pilot-gate",
        "--database-url",
        &db_url,
        "--admin-path",
        "/panel",
        "--master-key",
        "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=",
        "--admin-email",
        "ops@pilot.example",
        "--admin-password",
        "ProdStrongPass!2026",
    ])
    .unwrap();
    let db = DbPools::connect(&config.database_url).await.unwrap();
    db.run_migrations().await.unwrap();
    ensure_bootstrap_accounts(&config, &db).await.unwrap();

    // Production mode must NOT seed demo@pilot.local or INV-PILOT-2026
    let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&db.reader)
        .await
        .unwrap();
    assert_eq!(user_count, 1);

    let state = AppState::new(config, db).expect("build AppState");
    let app = build_app(state.clone()).unwrap();

    let login_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/panel/api/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "ops@pilot.example",
                        "password": "ProdStrongPass!2026"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_resp.status(), StatusCode::OK);
    let set_cookie = login_resp
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(set_cookie.contains("Path=/panel"));
    assert!(set_cookie.contains("Secure"));
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn w3_login_and_register_enforce_rate_limits_with_retry_after_and_preflight_bad_invite() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;

    // 1. 12 failed logins for same email return 401 INVALID_CREDENTIALS; 13th returns 429 RATE_LIMITED + Retry-After
    for attempt in 1..=13 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/console/api/auth/login")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "email": "demo@pilot.local",
                            "password": format!("wrong-pass-{attempt}")
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        if attempt <= 12 {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        } else {
            assert_eq!(resp.status(), StatusCode::TOO_MANY_REQUESTS);
            assert!(resp.headers().get(header::RETRY_AFTER).is_some());
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let body: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(body["error"]["code"], "RATE_LIMITED");
        }
    }

    // 2. 10 invalid invite code registrations return 400 CODE_INVALID; 11th returns 429 RATE_LIMITED + Retry-After
    for attempt in 1..=11 {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/console/api/auth/register")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "email": format!("brute_{attempt}@pilot.local"),
                            "displayName": "Brute User",
                            "password": "ValidPassword#2026",
                            "inviteCode": format!("INV-FAKE-{attempt:04}")
                        })
                        .to_string(),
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
