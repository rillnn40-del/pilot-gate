#![allow(clippy::unwrap_used, clippy::expect_used)]

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::shared::config::AppConfig;
use pilot_gate::shared::db::DbPools;
use tempfile::TempDir;
use tower::ServiceExt;

async fn setup_test_state(dir: &TempDir) -> AppState {
    let db_path = dir.path().join("slice0_int.db");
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
    AppState::new(config, db).expect("build AppState")
}

#[tokio::test]
async fn healthz_reports_ok_then_503_on_graceful_shutdown_signal() {
    let dir = TempDir::new().unwrap();
    let state = setup_test_state(&dir).await;
    let mut shutdown_rx = state.subscribe_shutdown();
    let app = build_app(state.clone()).unwrap();

    let ok_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), StatusCode::OK);
    assert!(
        ok_resp
            .headers()
            .get("x-request-id")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("req_")
    );
    let ok_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
    let ok_json: serde_json::Value = serde_json::from_slice(&ok_bytes).unwrap();
    assert_eq!(ok_json["status"], "ok");
    assert!(ok_json["serverNowMs"].as_i64().unwrap() > 1_700_000_000_000);

    // Initiate graceful shutdown
    state.initiate_shutdown();
    assert!(shutdown_rx.try_recv().is_ok());

    let drain_resp = app
        .oneshot(
            Request::builder()
                .uri("/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(drain_resp.status(), StatusCode::SERVICE_UNAVAILABLE);

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn full_router_isolates_console_spa_control_api_and_v1_data_plane() {
    let dir = TempDir::new().unwrap();
    let state = setup_test_state(&dir).await;
    let app = build_app(state.clone()).unwrap();

    // 1. Console SPA routes (/console, /console/, /console/__showcase) serve CSP-protected HTML
    let mut discovered_js = String::new();
    let mut discovered_css = String::new();
    for path in ["/console", "/console/", "/console/__showcase"] {
        let resp = app
            .clone()
            .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "SPA route failed: {path}");
        let csp = resp
            .headers()
            .get("content-security-policy")
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(csp.contains("script-src 'nonce-"));
        assert!(!csp.contains("script-src 'self'"));

        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let html = String::from_utf8(body.to_vec()).unwrap();
        assert!(!html.contains("__CSP_NONCE__"));
        assert!(!html.contains("__ADMIN_PATH__"));
        assert!(html.contains("/console/assets/"));

        let js_start = html.find("/console/assets/index-").unwrap();
        let js_rest = &html[js_start..];
        let js_end = js_rest.find('"').unwrap();
        let first_asset = &js_rest[..js_end];
        if first_asset.ends_with(".js") {
            discovered_js = first_asset.to_string();
        } else if first_asset.ends_with(".css") {
            discovered_css = first_asset.to_string();
        }
        for part in html.split('"') {
            if part.starts_with("/console/assets/") && part.ends_with(".js") {
                discovered_js = part.to_string();
            }
            if part.starts_with("/console/assets/") && part.ends_with(".css") {
                discovered_css = part.to_string();
            }
        }
    }
    assert!(
        !discovered_js.is_empty(),
        "expected rewritten .js asset in HTML"
    );
    assert!(
        !discovered_css.is_empty(),
        "expected rewritten .css asset in HTML"
    );

    // 2. Embedded hashed assets referenced by HTML load with immutable cache headers
    for asset in [&discovered_js, &discovered_css] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(asset.as_str())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "asset failed: {asset}");
        assert_eq!(
            resp.headers().get("cache-control").unwrap(),
            "public, max-age=31536000, immutable"
        );
    }

    // 3. Unknown control-plane API returns JSON 404 NOT_FOUND (both GET and POST)
    for (method, uri) in [
        (Method::GET, "/console/api/unknown"),
        (Method::POST, "/console/api/unknown"),
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        let body = resp.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "NOT_FOUND");
    }

    // 4. Unknown /v1/* data-plane route returns OpenAI-compatible 404 JSON envelope
    let v1_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/unknown-endpoint")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(v1_resp.status(), StatusCode::NOT_FOUND);
    let v1_body = v1_resp.into_body().collect().await.unwrap().to_bytes();
    let v1_json: serde_json::Value = serde_json::from_slice(&v1_body).unwrap();
    assert_eq!(v1_json["error"]["code"], "not_found");

    // 5. Routes outside /console do NOT fall back to SPA HTML
    let root_resp = app
        .oneshot(
            Request::builder()
                .uri("/outside-route")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(root_resp.status(), StatusCode::NOT_FOUND);

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn x_request_id_header_matches_error_envelope_request_id_across_all_paths() {
    let dir = TempDir::new().unwrap();
    let state = setup_test_state(&dir).await;
    let app = build_app(state.clone()).unwrap();

    // 1. Standard control-plane 404 fallback (/console/api/unknown)
    let api_404_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console/api/unknown")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(api_404_resp.status(), StatusCode::NOT_FOUND);
    let header_req_id_1 = api_404_resp
        .headers()
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let body_1 = api_404_resp.into_body().collect().await.unwrap().to_bytes();
    let json_1: serde_json::Value = serde_json::from_slice(&body_1).unwrap();
    assert_eq!(json_1["error"]["code"], "NOT_FOUND");
    assert_eq!(
        json_1["error"]["requestId"].as_str().unwrap(),
        header_req_id_1
    );

    // 2. Double-slash SPA subpath fallback (/console//api/unknown)
    let dbl_404_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console//api/unknown")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(dbl_404_resp.status(), StatusCode::NOT_FOUND);
    let header_req_id_2 = dbl_404_resp
        .headers()
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let body_2 = dbl_404_resp.into_body().collect().await.unwrap().to_bytes();
    let json_2: serde_json::Value = serde_json::from_slice(&body_2).unwrap();
    assert_eq!(json_2["error"]["code"], "NOT_FOUND");
    assert_eq!(
        json_2["error"]["requestId"].as_str().unwrap(),
        header_req_id_2
    );

    // 3. Business handler returning Err(ApiError::...) without explicit .with_request_id()
    let biz_401_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header("content-type", "application/json")
                .header("host", "127.0.0.1:8080")
                .header("origin", "http://127.0.0.1:8080")
                .body(Body::from(r#"{"email":"","password":""}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(biz_401_resp.status(), StatusCode::UNAUTHORIZED);
    let header_req_id_3 = biz_401_resp
        .headers()
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let body_3 = biz_401_resp.into_body().collect().await.unwrap().to_bytes();
    let json_3: serde_json::Value = serde_json::from_slice(&body_3).unwrap();
    assert_eq!(json_3["error"]["code"], "INVALID_CREDENTIALS");
    assert_eq!(
        json_3["error"]["requestId"].as_str().unwrap(),
        header_req_id_3
    );

    state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn exact_root_get_redirects_temporarily_to_configured_admin_path_only() {
    let dir = TempDir::new().unwrap();
    let default_state = setup_test_state(&dir).await;
    let default_app = build_app(default_state.clone()).unwrap();

    // Default /console admin_path: GET / -> 307 Location: /console/
    let root_default = default_app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(root_default.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(root_default.headers().get("location").unwrap(), "/console/");
    assert_eq!(
        root_default.headers().get("cache-control").unwrap(),
        "no-store"
    );
    assert_eq!(
        root_default
            .headers()
            .get("x-content-type-options")
            .unwrap(),
        "nosniff"
    );

    let outside_default = default_app
        .oneshot(
            Request::builder()
                .uri("/outside-route")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(outside_default.status(), StatusCode::NOT_FOUND);
    default_state.db.shutdown().await.unwrap();

    // Custom /panel admin_path: GET / -> 307 Location: /panel/
    let panel_db_path = dir.path().join("slice0_panel.db");
    let panel_db_url = format!(
        "sqlite://{}?mode=rwc",
        panel_db_path.to_string_lossy().replace('\\', "/")
    );
    let panel_config = AppConfig::parse_from([
        "pilot-gate",
        "--dev",
        "--database-url",
        &panel_db_url,
        "--admin-path",
        "/panel",
    ])
    .unwrap();
    let panel_db = DbPools::connect(&panel_config.database_url).await.unwrap();
    panel_db.run_migrations().await.unwrap();
    let panel_state = AppState::new(panel_config, panel_db).expect("build panel AppState");
    let panel_app = build_app(panel_state.clone()).unwrap();

    let root_panel = panel_app
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(root_panel.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(root_panel.headers().get("location").unwrap(), "/panel/");
    assert_eq!(
        root_panel.headers().get("cache-control").unwrap(),
        "no-store"
    );
    assert_eq!(
        root_panel.headers().get("x-content-type-options").unwrap(),
        "nosniff"
    );

    let outside_panel = panel_app
        .oneshot(
            Request::builder()
                .uri("/outside-route")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(outside_panel.status(), StatusCode::NOT_FOUND);

    panel_state.db.shutdown().await.unwrap();
}
