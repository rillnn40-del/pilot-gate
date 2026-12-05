#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::routing::post;
use axum::{Json, extract::State};
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::shared::config::AppConfig;
use pilot_gate::shared::db::DbPools;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

#[derive(Clone)]
struct MockSiteVerifyState {
    calls: Arc<AtomicUsize>,
}

async fn mock_siteverify_handler(
    State(state): State<MockSiteVerifyState>,
    Json(payload): Json<Value>,
) -> (StatusCode, Json<Value>) {
    state.calls.fetch_add(1, Ordering::SeqCst);
    let secret = payload["secret"].as_str().unwrap_or("");
    let token = payload["response"].as_str().unwrap_or("");

    if secret != "0x4AAAAAAA_TestSecretKey" {
        return (
            StatusCode::OK,
            Json(json!({ "success": false, "error-codes": ["invalid-input-secret"] })),
        );
    }

    match token {
        "tok_login_ok" => (
            StatusCode::OK,
            Json(json!({ "success": true, "action": "login" })),
        ),
        "tok_register_ok" => (
            StatusCode::OK,
            Json(json!({ "success": true, "action": "register" })),
        ),
        "tok_upstream_500" => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({ "error": "cloudflare outage" })),
        ),
        _ => (
            StatusCode::OK,
            Json(json!({ "success": false, "error-codes": ["invalid-input-response"] })),
        ),
    }
}

async fn spawn_mock_siteverify() -> (String, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let app = Router::new()
        .route("/siteverify", post(mock_siteverify_handler))
        .with_state(MockSiteVerifyState {
            calls: Arc::clone(&calls),
        });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/siteverify"), calls)
}

async fn setup_turnstile_app(dir: &TempDir, verify_url: String) -> (AppState, Router) {
    let db_path = dir.path().join("turnstile.db");
    let db_url = format!(
        "sqlite://{}?mode=rwc",
        db_path.to_string_lossy().replace('\\', "/")
    );
    let dist_dir = dir.path().join("dist");
    std::fs::create_dir_all(&dist_dir).unwrap();
    std::fs::write(
        dist_dir.join("index.html"),
        r#"<!doctype html><html><head>
<meta name="app-admin-base" content="__ADMIN_PATH__" />
<meta name="app-site-name" content="__SITE_NAME__" />
<meta name="app-turnstile-site-key" content="__TURNSTILE_SITE_KEY__" />
<title>__SITE_NAME__</title>
</head><body><script type="module" src="./assets/index.js" nonce="__CSP_NONCE__"></script></body></html>"#,
    )
    .unwrap();

    let dist_str = dist_dir.to_string_lossy().to_string();
    let config = AppConfig::parse_from([
        "pilot-gate",
        "--dev",
        "--allow-private-upstream",
        "--database-url",
        &db_url,
        "--dist-dir",
        &dist_str,
        "--site-name",
        "Yuara API",
        "--turnstile-site-key",
        "0x4AAAAAAA_TestSiteKey",
        "--turnstile-secret-key",
        "0x4AAAAAAA_TestSecretKey",
    ])
    .unwrap();

    let db = DbPools::connect(&config.database_url).await.unwrap();
    db.run_migrations().await.unwrap();
    ensure_bootstrap_accounts(&config, &db).await.unwrap();

    let state = AppState::new(config, db)
        .expect("build AppState")
        .with_turnstile_verify_url(verify_url);
    let app = build_app(state.clone()).unwrap();
    (state, app)
}

async fn post_json(app: &Router, uri: &str, payload: Value) -> (StatusCode, Value, Option<String>) {
    let resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri(uri)
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = resp.status();
    let set_cookie = resp
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(ToOwned::to_owned);
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let json = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, json, set_cookie)
}

#[tokio::test]
async fn turnstile_guards_login_and_register_fail_closed_and_injects_site_name() {
    let dir = TempDir::new().unwrap();
    let (verify_url, verify_calls) = spawn_mock_siteverify().await;
    let (_state, app) = setup_turnstile_app(&dir, verify_url).await;

    // 1. Console HTML carries PILOT_SITE_NAME + Turnstile site key + strict conditional CSP
    let html_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/console/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(html_resp.status(), StatusCode::OK);
    let csp = html_resp
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(csp.contains("https://challenges.cloudflare.com"));
    assert!(csp.contains("frame-src https://challenges.cloudflare.com"));
    assert!(!csp.contains("script-src 'self'"));
    let html = String::from_utf8(
        html_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(html.contains("<title>Yuara API</title>"));
    assert!(html.contains(r#"name="app-site-name" content="Yuara API""#));
    assert!(html.contains(r#"name="app-turnstile-site-key" content="0x4AAAAAAA_TestSiteKey""#));

    // 2. Login missing token -> 400 CAPTCHA_REQUIRED, zero siteverify calls
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/login",
        json!({
            "email": "admin@pilot.local",
            "password": "pilot-admin-dev"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "CAPTCHA_REQUIRED");
    assert!(cookie.is_none());
    assert_eq!(verify_calls.load(Ordering::SeqCst), 0);

    // 3. Login with invalid token -> 400 CAPTCHA_FAILED
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/login",
        json!({
            "email": "admin@pilot.local",
            "password": "pilot-admin-dev",
            "turnstileToken": "tok_invalid"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "CAPTCHA_FAILED");
    assert!(cookie.is_none());

    // 4. Login with register-action token -> 400 CAPTCHA_FAILED (action mismatch)
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/login",
        json!({
            "email": "admin@pilot.local",
            "password": "pilot-admin-dev",
            "turnstileToken": "tok_register_ok"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "CAPTCHA_FAILED");
    assert!(cookie.is_none());

    // 5. Upstream 500 -> Fail-closed 503 CAPTCHA_UNAVAILABLE
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/login",
        json!({
            "email": "admin@pilot.local",
            "password": "pilot-admin-dev",
            "turnstileToken": "tok_upstream_500"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"]["code"], "CAPTCHA_UNAVAILABLE");
    assert!(cookie.is_none());

    // 6. Login with valid login token -> 200 OK + session cookie
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/login",
        json!({
            "email": "admin@pilot.local",
            "password": "pilot-admin-dev",
            "turnstileToken": "tok_login_ok"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(body["session"]["email"], "admin@pilot.local");
    assert!(cookie.is_some());

    // 7. Register missing token -> 400 CAPTCHA_REQUIRED (dev invite code INV-PILOT-2026 stays unused)
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/register",
        json!({
            "inviteCode": "INV-PILOT-2026",
            "email": "newuser@pilot.local",
            "displayName": "New User",
            "password": "StrongUserPass#2026"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "CAPTCHA_REQUIRED");
    assert!(cookie.is_none());

    // 8. Register with login-action token -> 400 CAPTCHA_FAILED (action mismatch; invite still unused)
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/register",
        json!({
            "inviteCode": "INV-PILOT-2026",
            "email": "newuser@pilot.local",
            "displayName": "New User",
            "password": "StrongUserPass#2026",
            "turnstileToken": "tok_login_ok"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["code"], "CAPTCHA_FAILED");
    assert!(cookie.is_none());

    // 9. Register with valid register token -> 201 Created + session cookie
    let (st, body, cookie) = post_json(
        &app,
        "/console/api/auth/register",
        json!({
            "inviteCode": "INV-PILOT-2026",
            "email": "newuser@pilot.local",
            "displayName": "New User",
            "password": "StrongUserPass#2026",
            "turnstileToken": "tok_register_ok"
        }),
    )
    .await;
    assert_eq!(st, StatusCode::CREATED);
    assert_eq!(body["session"]["email"], "newuser@pilot.local");
    assert!(cookie.is_some());
}

#[test]
fn docker_compose_forwards_site_name_and_turnstile_env_vars() {
    let compose = include_str!("../docker-compose.yml");
    for env_key in [
        "PILOT_SITE_NAME",
        "PILOT_TURNSTILE_SITE_KEY",
        "PILOT_TURNSTILE_SECRET_KEY",
    ] {
        assert!(
            compose.contains(env_key),
            "docker-compose.yml must forward {env_key} to avoid silent fail-open in container deployments"
        );
    }
}

#[tokio::test]
async fn turnstile_503_outage_does_not_consume_register_rate_limit_and_prod_enforces_action_and_hostname()
 {
    let dir = TempDir::new().unwrap();
    let app_mock = Router::new().route(
        "/siteverify",
        post(|Json(payload): Json<Value>| async move {
            match payload["response"].as_str().unwrap_or("") {
                "tok_upstream_500" => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(json!({ "error": "cloudflare outage" })),
                ),
                "tok_missing_action" => (
                    StatusCode::OK,
                    Json(json!({ "success": true, "hostname": "llm.example.com" })),
                ),
                "tok_wrong_host" => (
                    StatusCode::OK,
                    Json(json!({
                        "success": true,
                        "action": "login",
                        "hostname": "evil.example.org"
                    })),
                ),
                "tok_prod_ok" => (
                    StatusCode::OK,
                    Json(json!({
                        "success": true,
                        "action": "login",
                        "hostname": "llm.example.com"
                    })),
                ),
                "tok_register_ok" => (
                    StatusCode::OK,
                    Json(json!({
                        "success": true,
                        "action": "register",
                        "hostname": "127.0.0.1"
                    })),
                ),
                _ => (
                    StatusCode::OK,
                    Json(json!({ "success": false, "error-codes": ["invalid-input-response"] })),
                ),
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app_mock).await;
    });
    let verify_url = format!("http://{addr}/siteverify");

    // Part A: 12 consecutive Cloudflare 500 outages on /register must ALL return 503 (never 429)
    // and must not block a subsequent valid registration.
    let (_dev_state, dev_app) = setup_turnstile_app(&dir, verify_url.clone()).await;
    for _ in 0..12 {
        let (st, body, _) = post_json(
            &dev_app,
            "/console/api/auth/register",
            json!({
                "inviteCode": "INV-PILOT-2026",
                "email": "outage-retry@pilot.local",
                "displayName": "Outage Retry",
                "password": "StrongUserPass#2026",
                "turnstileToken": "tok_upstream_500"
            }),
        )
        .await;
        assert_eq!(st, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["error"]["code"], "CAPTCHA_UNAVAILABLE");
    }
    let (st_ok, body_ok, cookie_ok) = post_json(
        &dev_app,
        "/console/api/auth/register",
        json!({
            "inviteCode": "INV-PILOT-2026",
            "email": "outage-retry@pilot.local",
            "displayName": "Outage Retry",
            "password": "StrongUserPass#2026",
            "turnstileToken": "tok_register_ok"
        }),
    )
    .await;
    assert_eq!(st_ok, StatusCode::CREATED);
    assert_eq!(body_ok["session"]["email"], "outage-retry@pilot.local");
    assert!(cookie_ok.is_some());

    // Part B: Non-dev production mode enforces strict `action` + `hostname` binding against request Host
    let prod_db_path = dir.path().join("turnstile_prod.db");
    let prod_db_url = format!(
        "sqlite://{}?mode=rwc",
        prod_db_path.to_string_lossy().replace('\\', "/")
    );
    let dist_str = dir.path().join("dist").to_string_lossy().to_string();
    let prod_cfg = AppConfig::parse_from([
        "pilot-gate",
        "--allow-private-upstream",
        "--database-url",
        &prod_db_url,
        "--dist-dir",
        &dist_str,
        "--master-key",
        "bW9jay1wcm9kLW1hc3Rlci1rZXktMzItYnl0ZXMtaGVyZQ==",
        "--admin-email",
        "admin@llm.example.com",
        "--admin-password",
        "ProdAdminPass#2026!",
        "--turnstile-site-key",
        "0x4AAAAAAA_ProdSiteKey",
        "--turnstile-secret-key",
        "0x4AAAAAAA_ProdSecretKey",
    ])
    .unwrap();
    let prod_db = DbPools::connect(&prod_cfg.database_url).await.unwrap();
    prod_db.run_migrations().await.unwrap();
    ensure_bootstrap_accounts(&prod_cfg, &prod_db)
        .await
        .unwrap();
    let prod_state = AppState::new(prod_cfg, prod_db)
        .unwrap()
        .with_turnstile_verify_url(verify_url);
    let prod_app = build_app(prod_state).unwrap();

    let post_prod_login = |token: &'static str| {
        let app = prod_app.clone();
        async move {
            let resp = app
                .oneshot(
                    Request::builder()
                        .method(Method::POST)
                        .uri("/console/api/auth/login")
                        .header(header::HOST, "llm.example.com:443")
                        .header(header::ORIGIN, "https://llm.example.com")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(
                            json!({
                                "email": "admin@llm.example.com",
                                "password": "ProdAdminPass#2026!",
                                "turnstileToken": token
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap();
            let status = resp.status();
            let bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let json = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
            (status, json)
        }
    };

    // Missing `action` in production MUST fail-closed (400 CAPTCHA_FAILED)
    let (st_no_action, body_no_action) = post_prod_login("tok_missing_action").await;
    assert_eq!(st_no_action, StatusCode::BAD_REQUEST);
    assert_eq!(body_no_action["error"]["code"], "CAPTCHA_FAILED");

    // Mismatched `hostname` in production MUST fail-closed (400 CAPTCHA_FAILED)
    let (st_wrong_host, body_wrong_host) = post_prod_login("tok_wrong_host").await;
    assert_eq!(st_wrong_host, StatusCode::BAD_REQUEST);
    assert_eq!(body_wrong_host["error"]["code"], "CAPTCHA_FAILED");

    // Exact matching `action` + `hostname` succeeds (200 OK)
    let (st_prod_ok, body_prod_ok) = post_prod_login("tok_prod_ok").await;
    assert_eq!(st_prod_ok, StatusCode::OK);
    assert_eq!(body_prod_ok["session"]["email"], "admin@llm.example.com");
}
