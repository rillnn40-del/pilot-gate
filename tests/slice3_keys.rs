#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::IntoResponse;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::shared::config::AppConfig;
use pilot_gate::shared::crypto;
use pilot_gate::shared::db::DbPools;
use pilot_gate::shared::error::now_ms;
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

struct TestSession {
    cookie: String,
    csrf_token: String,
}

async fn setup_dev_app(dir: &TempDir) -> (AppState, Router) {
    let db_path = dir.path().join("slice3_keys.db");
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
        "/console",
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

async fn login_user(app: &Router, email: &str, password: &str) -> TestSession {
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
                    json!({
                        "email": email,
                        "password": password,
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let cookie = extract_cookie_pair(
        resp.headers()
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap(),
    );
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    let csrf_token = body["session"]["csrfToken"].as_str().unwrap().to_string();
    TestSession { cookie, csrf_token }
}

fn authed_request(
    method: Method,
    uri: &str,
    session: &TestSession,
    json_body: Option<Value>,
) -> Request<Body> {
    let mut builder = Request::builder()
        .method(method.clone())
        .uri(uri)
        .header(header::HOST, "127.0.0.1:8080")
        .header(header::COOKIE, &session.cookie);

    if matches!(
        method,
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    ) {
        builder = builder
            .header(header::ORIGIN, "http://127.0.0.1:8080")
            .header("x-csrf-token", &session.csrf_token);
    }

    if let Some(payload) = json_body {
        builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(payload.to_string()))
            .unwrap()
    } else {
        builder.body(Body::empty()).unwrap()
    }
}

#[tokio::test]
async fn create_key_returns_plaintext_only_once_on_201_and_enforces_csrf_and_validation() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;
    let demo = login_user(&app, "demo@pilot.local", "pilot-user-dev").await;

    // 1. Unauthenticated GET /console/api/keys -> 401 SESSION_EXPIRED
    let unauth_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/api/keys")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

    // 2. Missing X-CSRF-Token on POST /console/api/keys -> 403 CSRF_VALIDATION_FAILED
    let missing_csrf_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/keys")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::COOKIE, &demo.cookie)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "name": "No CSRF",
                        "rpmLimit": 60,
                        "quotaLimitNanoUsd": null,
                        "allowedModels": [],
                        "expiresAtMs": null
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_csrf_resp.status(), StatusCode::FORBIDDEN);
    let csrf_err_bytes = missing_csrf_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let csrf_err_json: Value = serde_json::from_slice(&csrf_err_bytes).unwrap();
    assert_eq!(csrf_err_json["error"]["code"], "CSRF_VALIDATION_FAILED");

    // 3. Invalid parameters (rpmLimit out of 1..=10000) -> 400 VALIDATION_FAILED
    let invalid_rpm_resp = app
        .clone()
        .oneshot(authed_request(
            Method::POST,
            "/console/api/keys",
            &demo,
            Some(json!({
                "name": "Bad RPM",
                "rpmLimit": 10001,
                "quotaLimitNanoUsd": null,
                "allowedModels": [],
                "expiresAtMs": null
            })),
        ))
        .await
        .unwrap();
    assert_eq!(invalid_rpm_resp.status(), StatusCode::BAD_REQUEST);
    let invalid_rpm_bytes = invalid_rpm_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let invalid_rpm_json: Value = serde_json::from_slice(&invalid_rpm_bytes).unwrap();
    assert_eq!(invalid_rpm_json["error"]["code"], "VALIDATION_FAILED");
    assert!(invalid_rpm_json["error"]["fields"]["rpmLimit"].is_string());

    // 4. Valid POST /console/api/keys -> 201 Created with plaintextKey returned once
    let exp_ms = now_ms() + 86_400_000;
    let create_resp = app
        .clone()
        .oneshot(authed_request(
            Method::POST,
            "/console/api/keys",
            &demo,
            Some(json!({
                "name": "  Cursor IDE Key  ",
                "rpmLimit": 120,
                "quotaLimitNanoUsd": 5_000_000_000_i64,
                "allowedModels": ["gpt-4o", "claude-3-7-sonnet", "gpt-4o"],
                "expiresAtMs": exp_ms
            })),
        ))
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);

    let create_bytes = create_resp.into_body().collect().await.unwrap().to_bytes();
    let create_json: Value = serde_json::from_slice(&create_bytes).unwrap();
    assert!(create_json["serverNowMs"].as_i64().unwrap() > 1_700_000_000_000);

    let plaintext = create_json["plaintextKey"].as_str().unwrap().to_string();
    assert!(plaintext.starts_with("sk-pilot-"));
    assert!(plaintext.len() >= 57);

    let key_dto = &create_json["key"];
    let key_id = key_dto["id"].as_str().unwrap().to_string();
    assert_eq!(key_dto["name"], "Cursor IDE Key");
    assert_eq!(key_dto["keyMask"], crypto::mask_secret(&plaintext));
    assert_eq!(key_dto["enabled"], true);
    assert_eq!(key_dto["rpmLimit"], 120);
    assert_eq!(key_dto["quotaLimitNanoUsd"], 5_000_000_000_i64);
    assert_eq!(key_dto["quotaUsedNanoUsd"], 0);
    assert_eq!(
        key_dto["allowedModels"],
        json!(["gpt-4o", "claude-3-7-sonnet"])
    );
    assert_eq!(key_dto["expiresAtMs"], exp_ms);
    assert_eq!(key_dto["version"], 1);
    assert!(key_dto["lastUsedAtMs"].is_null());
    assert!(key_dto.get("plaintextKey").is_none());

    // 5. Verify SQLite stores ONLY SHA-256 hash and mask, zero plaintext
    let stored_hash: String = sqlx::query_scalar("SELECT key_hash FROM virtual_keys WHERE id = ?")
        .bind(&key_id)
        .fetch_one(&state.db.reader)
        .await
        .unwrap();
    assert_eq!(stored_hash, crypto::sha256_hex(&plaintext));
    assert!(!stored_hash.contains("sk-pilot-"));

    // 6. Subsequent GET /console/api/keys has NO plaintextKey anywhere in payload
    let list_resp = app
        .clone()
        .oneshot(authed_request(
            Method::GET,
            "/console/api/keys",
            &demo,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_bytes = list_resp.into_body().collect().await.unwrap().to_bytes();
    let list_raw_text = std::str::from_utf8(&list_bytes).unwrap();
    assert!(
        !list_raw_text.contains(&plaintext),
        "GET /keys must never leak plaintext key"
    );
    assert!(!list_raw_text.contains("plaintextKey"));

    let list_json: Value = serde_json::from_slice(&list_bytes).unwrap();
    let keys_arr = list_json["keys"].as_array().unwrap();
    assert_eq!(keys_arr.len(), 1);
    assert_eq!(keys_arr[0]["id"], key_id);
    assert_eq!(keys_arr[0]["keyMask"], crypto::mask_secret(&plaintext));

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn enforces_cross_tenant_idor_404_optimistic_concurrency_412_and_strict_204_delete() {
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;
    let admin = login_user(&app, "admin@pilot.local", "pilot-admin-dev").await;
    let demo = login_user(&app, "demo@pilot.local", "pilot-user-dev").await;

    let initial_exp = now_ms() + 3_600_000;
    let create_resp = app
        .clone()
        .oneshot(authed_request(
            Method::POST,
            "/console/api/keys",
            &demo,
            Some(json!({
                "name": "Demo Tenant Key",
                "rpmLimit": 60,
                "quotaLimitNanoUsd": 2_000_000_000_i64,
                "allowedModels": ["gpt-4o"],
                "expiresAtMs": initial_exp
            })),
        ))
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let create_body: Value =
        serde_json::from_slice(&create_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let demo_key_id = create_body["key"]["id"].as_str().unwrap().to_string();

    // 1. Cross-tenant isolation: Admin (another user_id) listing their own keys does NOT see demo's key
    let admin_list_resp = app
        .clone()
        .oneshot(authed_request(
            Method::GET,
            "/console/api/keys",
            &admin,
            None,
        ))
        .await
        .unwrap();
    let admin_list_json: Value = serde_json::from_slice(
        &admin_list_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(admin_list_json["keys"].as_array().unwrap().len(), 0);

    // 2. Cross-tenant IDOR on PATCH /keys/{id} -> 404 NOT_FOUND (even with wrong expectedVersion!)
    let idor_patch_resp = app
        .clone()
        .oneshot(authed_request(
            Method::PATCH,
            &format!("/console/api/keys/{demo_key_id}"),
            &admin,
            Some(json!({
                "expectedVersion": 999,
                "enabled": false
            })),
        ))
        .await
        .unwrap();
    assert_eq!(idor_patch_resp.status(), StatusCode::NOT_FOUND);
    let idor_patch_json: Value = serde_json::from_slice(
        &idor_patch_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(idor_patch_json["error"]["code"], "NOT_FOUND");

    // 3. Cross-tenant IDOR on DELETE /keys/{id} -> 404 NOT_FOUND
    let idor_del_resp = app
        .clone()
        .oneshot(authed_request(
            Method::DELETE,
            &format!("/console/api/keys/{demo_key_id}"),
            &admin,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(idor_del_resp.status(), StatusCode::NOT_FOUND);

    // 4. Optimistic lock update (version 1 -> 2), testing partial update (omitted nullable fields preserved)
    let patch_v1_resp = app
        .clone()
        .oneshot(authed_request(
            Method::PATCH,
            &format!("/console/api/keys/{demo_key_id}"),
            &demo,
            Some(json!({
                "expectedVersion": 1,
                "name": "Renamed Demo Key",
                "rpmLimit": 300
            })),
        ))
        .await
        .unwrap();
    assert_eq!(patch_v1_resp.status(), StatusCode::OK);
    let patch_v1_json: Value = serde_json::from_slice(
        &patch_v1_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(patch_v1_json["key"]["version"], 2);
    assert_eq!(patch_v1_json["key"]["name"], "Renamed Demo Key");
    assert_eq!(patch_v1_json["key"]["rpmLimit"], 300);
    // Omitted nullable fields MUST remain intact!
    assert_eq!(patch_v1_json["key"]["quotaLimitNanoUsd"], 2_000_000_000_i64);
    assert_eq!(patch_v1_json["key"]["expiresAtMs"], initial_exp);

    // 5. Stale expectedVersion (1 != 2) -> 412 CONFLICT_STALE_VERSION
    let stale_resp = app
        .clone()
        .oneshot(authed_request(
            Method::PATCH,
            &format!("/console/api/keys/{demo_key_id}"),
            &demo,
            Some(json!({
                "expectedVersion": 1,
                "name": "Stale Overwrite Attempt"
            })),
        ))
        .await
        .unwrap();
    assert_eq!(stale_resp.status(), StatusCode::PRECONDITION_FAILED);
    let stale_json: Value =
        serde_json::from_slice(&stale_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    assert_eq!(stale_json["error"]["code"], "CONFLICT_STALE_VERSION");

    // 6. Explicit null clears nullable fields (version 2 -> 3)
    let clear_nulls_resp = app
        .clone()
        .oneshot(authed_request(
            Method::PATCH,
            &format!("/console/api/keys/{demo_key_id}"),
            &demo,
            Some(json!({
                "expectedVersion": 2,
                "quotaLimitNanoUsd": null,
                "expiresAtMs": null
            })),
        ))
        .await
        .unwrap();
    assert_eq!(clear_nulls_resp.status(), StatusCode::OK);
    let clear_nulls_json: Value = serde_json::from_slice(
        &clear_nulls_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    assert_eq!(clear_nulls_json["key"]["version"], 3);
    assert!(clear_nulls_json["key"]["quotaLimitNanoUsd"].is_null());
    assert!(clear_nulls_json["key"]["expiresAtMs"].is_null());

    // 7. Concurrent PATCH race at expectedVersion = 3: exactly one wins 200, one gets 412
    let req_a = authed_request(
        Method::PATCH,
        &format!("/console/api/keys/{demo_key_id}"),
        &demo,
        Some(json!({
            "expectedVersion": 3,
            "name": "Concurrent Writer A"
        })),
    );
    let req_b = authed_request(
        Method::PATCH,
        &format!("/console/api/keys/{demo_key_id}"),
        &demo,
        Some(json!({
            "expectedVersion": 3,
            "name": "Concurrent Writer B"
        })),
    );
    let (res_a, res_b) = tokio::join!(app.clone().oneshot(req_a), app.clone().oneshot(req_b));
    let statuses = [res_a.unwrap().status(), res_b.unwrap().status()];
    assert!(statuses.contains(&StatusCode::OK));
    assert!(statuses.contains(&StatusCode::PRECONDITION_FAILED));

    // 8. DELETE /console/api/keys/{id} -> 204 No Content with strictly 0-byte body
    let del_resp = app
        .clone()
        .oneshot(authed_request(
            Method::DELETE,
            &format!("/console/api/keys/{demo_key_id}"),
            &demo,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::NO_CONTENT);
    let del_bytes = del_resp.into_body().collect().await.unwrap().to_bytes();
    assert!(
        del_bytes.is_empty(),
        "204 No Content response body must be strictly 0 bytes"
    );

    // Deleting again -> 404 NOT_FOUND
    let del_again_resp = app
        .clone()
        .oneshot(authed_request(
            Method::DELETE,
            &format!("/console/api/keys/{demo_key_id}"),
            &demo,
            None,
        ))
        .await
        .unwrap();
    assert_eq!(del_again_resp.status(), StatusCode::NOT_FOUND);

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn rate_limiter_returns_429_with_retry_after_and_patch_rpm_increase_takes_effect_immediately()
{
    let dir = TempDir::new().unwrap();
    let (state, app) = setup_dev_app(&dir).await;
    let demo = login_user(&app, "demo@pilot.local", "pilot-user-dev").await;

    let create_resp = app
        .clone()
        .oneshot(authed_request(
            Method::POST,
            "/console/api/keys",
            &demo,
            Some(json!({
                "name": "Rate Limited Key",
                "rpmLimit": 2,
                "quotaLimitNanoUsd": null,
                "allowedModels": [],
                "expiresAtMs": null
            })),
        ))
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::CREATED);
    let create_json: Value =
        serde_json::from_slice(&create_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let key_id = create_json["key"]["id"].as_str().unwrap().to_string();

    // Consume initial 2 RPM burst
    assert!(state.rate_limiter.check(&key_id, 2).is_ok());
    assert!(state.rate_limiter.check(&key_id, 2).is_ok());

    // 3rd request hits GCRA limit -> 429 + Retry-After >= 1 on both OpenAI and API envelopes
    let retry_secs = state.rate_limiter.check(&key_id, 2).unwrap_err();
    assert!(retry_secs >= 1);

    let openai_429 = state
        .rate_limiter
        .check_openai(&key_id, 2)
        .unwrap_err()
        .into_response();
    assert_eq!(openai_429.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_hdr: u64 = openai_429
        .headers()
        .get(header::RETRY_AFTER)
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!(retry_hdr >= 1);

    let api_429 = state
        .rate_limiter
        .check_api(&key_id, 2)
        .unwrap_err()
        .into_response();
    assert_eq!(api_429.status(), StatusCode::TOO_MANY_REQUESTS);
    assert!(api_429.headers().get(header::RETRY_AFTER).is_some());

    // PATCH key to increase rpmLimit from 2 -> 25; limiter bucket is invalidated/rebuilt immediately
    let patch_resp = app
        .clone()
        .oneshot(authed_request(
            Method::PATCH,
            &format!("/console/api/keys/{key_id}"),
            &demo,
            Some(json!({
                "expectedVersion": 1,
                "rpmLimit": 25
            })),
        ))
        .await
        .unwrap();
    assert_eq!(patch_resp.status(), StatusCode::OK);

    for _ in 0..25 {
        assert!(
            state.rate_limiter.check(&key_id, 25).is_ok(),
            "dynamically increased RPM must take effect immediately without waiting out old cooldown"
        );
    }
    assert!(state.rate_limiter.check(&key_id, 25).is_err());

    state.db.shutdown().await.unwrap();
}
