#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use http_body_util::BodyExt;
use pilot_gate::app::{AppState, build_app};
use pilot_gate::features::auth::ensure_bootstrap_accounts;
use pilot_gate::features::channels::ensure_dev_channels_and_pricings;
use pilot_gate::shared::config::{AppConfig, CliArgs};
use pilot_gate::shared::db::DbPools;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

struct AuditHarness {
    state: AppState,
    app: Router,
    admin_cookie: String,
    tenant_a_cookie: String,
    tenant_a_csrf: String,
    tenant_b_cookie: String,
    tenant_b_csrf: String,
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

async fn login_console(app: &Router, email: &str, password: &str) -> (String, String) {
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
    let csrf = body["session"]["csrfToken"].as_str().unwrap().to_string();
    (cookie, csrf)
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

async fn spawn_audit_harness(dir: &TempDir, label: &str) -> AuditHarness {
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

    let (admin_cookie, admin_csrf) =
        login_console(&app, "admin@pilot.local", "StrongAdminPass#2026").await;
    let (tenant_a_cookie, tenant_a_csrf) =
        login_console(&app, "demo@pilot.local", "pilot-user-dev").await;

    let (inv_st, inv_body) = console_json(
        &app,
        Method::POST,
        "/console/api/admin/codes/invites",
        &admin_cookie,
        &admin_csrf,
        Some(json!({ "count": 1, "note": "audit tenant b" })),
    )
    .await;
    assert_eq!(inv_st, StatusCode::CREATED);
    let code = inv_body["codes"][0]["code"].as_str().unwrap().to_string();

    let reg_resp = app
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
                        "email": "tenant-b@pilot.local",
                        "displayName": "Tenant B",
                        "password": "StrongTenantBPass#2026",
                        "inviteCode": code
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(reg_resp.status(), StatusCode::CREATED);
    let tenant_b_cookie = extract_cookie(&reg_resp);
    let reg_bytes = reg_resp.into_body().collect().await.unwrap().to_bytes();
    let reg_json: Value = serde_json::from_slice(&reg_bytes).unwrap();
    let tenant_b_csrf = reg_json["session"]["csrfToken"]
        .as_str()
        .unwrap()
        .to_string();

    AuditHarness {
        state,
        app,
        admin_cookie,
        tenant_a_cookie,
        tenant_a_csrf,
        tenant_b_cookie,
        tenant_b_csrf,
    }
}

#[tokio::test]
async fn http_client_blocks_loopback_at_connect_layer_to_defeat_dns_rebinding_toctou() {
    let dir = TempDir::new().unwrap();
    let h = spawn_audit_harness(&dir, "audit_ssrf_connect").await;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_bg = Arc::clone(&hits);

    let accept_task = tokio::spawn(async move {
        if listener.accept().await.is_ok() {
            hits_bg.fetch_add(1, Ordering::SeqCst);
        }
    });

    // Simulate the second phase of a DNS rebinding attack where preflight passed,
    // and reqwest resolves `localhost` -> `127.0.0.1` / `::1` at socket connect time.
    let res = h
        .state
        .http_client
        .get(format!("http://localhost:{port}/v1/models"))
        .send()
        .await;

    assert!(
        res.is_err(),
        "AppState.http_client MUST reject private/loopback resolution at the connect layer when allow_private_upstream=false"
    );
    assert_eq!(
        hits.load(Ordering::SeqCst),
        0,
        "Zero TCP connections may reach loopback listener when allow_private_upstream=false"
    );

    accept_task.abort();
    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn double_slash_console_serves_spa_while_double_slash_api_and_assets_never_swallow_404() {
    let dir = TempDir::new().unwrap();
    let h = spawn_audit_harness(&dir, "audit_double_slash").await;

    // 1. `/console//` MUST return 200 HTML with strict nonce CSP and zero residual placeholders
    let spa_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console//")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(spa_resp.status(), StatusCode::OK);
    let csp = spa_resp
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(csp.contains("script-src 'nonce-"));
    assert!(!csp.contains("script-src 'self'"));

    let html = String::from_utf8(
        spa_resp
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .to_vec(),
    )
    .unwrap();
    assert!(!html.contains("__CSP_NONCE__"));
    assert!(!html.contains("__ADMIN_PATH__"));

    // 2. `/console//api/unknown` MUST return 404 JSON NOT_FOUND, NEVER 200 SPA HTML!
    for method in [Method::GET, Method::POST] {
        let api_resp = h
            .app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method.clone())
                    .uri("/console//api/unknown")
                    .header(header::HOST, "127.0.0.1:8080")
                    .header(header::ORIGIN, "http://127.0.0.1:8080")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            api_resp.status(),
            StatusCode::NOT_FOUND,
            "expected 404 JSON for {method} /console//api/unknown"
        );
        let bytes = api_resp.into_body().collect().await.unwrap().to_bytes();
        let body: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["error"]["code"], "NOT_FOUND");
    }

    // 3. `/console//assets/missing.js` MUST return 404, NEVER 200 SPA HTML!
    let asset_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console//assets/missing.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(asset_resp.status(), StatusCode::NOT_FOUND);

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn playground_raw_api_key_enforces_ownership_before_leaking_disabled_or_quota_state() {
    let dir = TempDir::new().unwrap();
    let h = spawn_audit_harness(&dir, "audit_pg_oracle").await;

    // Tenant B creates a key with quotaLimitNanoUsd = 0 (exhausted) and another disabled key
    let (st_quota, quota_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/keys",
        &h.tenant_b_cookie,
        &h.tenant_b_csrf,
        Some(json!({
            "name": "Tenant B Zero Quota Key",
            "rpmLimit": 60,
            "quotaLimitNanoUsd": 0,
            "allowedModels": [],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(st_quota, StatusCode::CREATED);
    let b_exhausted_raw = quota_body["plaintextKey"].as_str().unwrap().to_string();

    let (st_dis, dis_body) = console_json(
        &h.app,
        Method::POST,
        "/console/api/keys",
        &h.tenant_b_cookie,
        &h.tenant_b_csrf,
        Some(json!({
            "name": "Tenant B Disabled Key",
            "rpmLimit": 60,
            "quotaLimitNanoUsd": null,
            "allowedModels": [],
            "expiresAtMs": null
        })),
    )
    .await;
    assert_eq!(st_dis, StatusCode::CREATED);
    let b_dis_id = dis_body["key"]["id"].as_str().unwrap();
    let b_dis_raw = dis_body["plaintextKey"].as_str().unwrap().to_string();

    let (patch_st, _) = console_json(
        &h.app,
        Method::PATCH,
        &format!("/console/api/keys/{b_dis_id}"),
        &h.tenant_b_cookie,
        &h.tenant_b_csrf,
        Some(json!({ "expectedVersion": 1, "enabled": false })),
    )
    .await;
    assert_eq!(patch_st, StatusCode::OK);

    // Tenant A probes Tenant B's exhausted and disabled raw keys via Playground:
    // BOTH must return uniform 403 FORBIDDEN ("virtual key does not belong to current user"),
    // NEVER leaking 429 INSUFFICIENT_QUOTA or "virtual key is disabled"!
    for foreign_raw in [&b_exhausted_raw, &b_dis_raw] {
        let (probe_st, probe_body) = console_json(
            &h.app,
            Method::POST,
            "/console/api/playground/completions",
            &h.tenant_a_cookie,
            &h.tenant_a_csrf,
            Some(json!({
                "rawApiKey": foreign_raw,
                "model": "gpt-4o-mini",
                "messages": [{ "role": "user", "content": "probe" }]
            })),
        )
        .await;
        assert_eq!(probe_st, StatusCode::FORBIDDEN);
        assert_eq!(probe_body["error"]["code"], "FORBIDDEN");
        assert_eq!(
            probe_body["error"]["message"],
            "virtual key does not belong to current user"
        );
    }

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn csrf_referer_fallback_blocks_cross_origin_writes_when_origin_header_is_absent() {
    let dir = TempDir::new().unwrap();
    let h = spawn_audit_harness(&dir, "audit_csrf_referer").await;

    // 1. Cross-origin Referer with absent Origin on POST /auth/login MUST be rejected with 403
    let cross_ref_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::HOST, "127.0.0.1:8080")
                .header(
                    header::REFERER,
                    "https://evil.attacker.example/phishing.html",
                )
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "admin@pilot.local",
                        "password": "StrongAdminPass#2026"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cross_ref_resp.status(), StatusCode::FORBIDDEN);
    let cross_bytes = cross_ref_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    let cross_json: Value = serde_json::from_slice(&cross_bytes).unwrap();
    assert_eq!(cross_json["error"]["code"], "CSRF_VALIDATION_FAILED");

    // 2. Same-origin Referer with absent Origin on POST /auth/login succeeds with 200 OK
    let same_ref_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::REFERER, "http://127.0.0.1:8080/console/overview")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "admin@pilot.local",
                        "password": "StrongAdminPass#2026"
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(same_ref_resp.status(), StatusCode::OK);

    // 3. Overlong password (64 KiB) on login is rejected cleanly as 401 INVALID_CREDENTIALS
    let huge_pw = "A".repeat(65_536);
    let huge_resp = h
        .app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/console/api/auth/login")
                .header(header::HOST, "127.0.0.1:8080")
                .header(header::ORIGIN, "http://127.0.0.1:8080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({
                        "email": "admin@pilot.local",
                        "password": huge_pw
                    })
                    .to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(huge_resp.status(), StatusCode::UNAUTHORIZED);
    let huge_bytes = huge_resp.into_body().collect().await.unwrap().to_bytes();
    let huge_json: Value = serde_json::from_slice(&huge_bytes).unwrap();
    assert_eq!(huge_json["error"]["code"], "INVALID_CREDENTIALS");

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn control_plane_api_responses_carry_hardened_anti_framing_and_noindex_headers() {
    let dir = TempDir::new().unwrap();
    let h = spawn_audit_harness(&dir, "audit_api_headers").await;

    for cookie in [None, Some(h.admin_cookie.as_str())] {
        let mut req_builder = Request::builder()
            .method(Method::GET)
            .uri("/console/api/bootstrap")
            .header(header::HOST, "127.0.0.1:8080");
        if let Some(c) = cookie {
            req_builder = req_builder.header(header::COOKIE, c);
        }
        let resp = h
            .app
            .clone()
            .oneshot(req_builder.body(Body::empty()).unwrap())
            .await
            .unwrap();

        let headers = resp.headers();
        assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-store");
        assert_eq!(
            headers.get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        assert_eq!(headers.get(header::X_FRAME_OPTIONS).unwrap(), "DENY");
        assert_eq!(headers.get(header::REFERRER_POLICY).unwrap(), "no-referrer");
        assert_eq!(headers.get("x-robots-tag").unwrap(), "noindex, nofollow");
    }

    h.state.db.shutdown().await.unwrap();
}

#[tokio::test]
async fn dist_dir_override_blocks_path_traversal_and_out_of_root_symlinks() {
    use pilot_gate::app::build_app_with_spa;
    use pilot_gate::shared::embedded_spa::{EmbeddedSpa, SpaError};

    let outer = TempDir::new().unwrap();
    let outside_secret = outer.path().join("secret.env");
    std::fs::write(&outside_secret, "PILOT_MASTER_KEY=LEAKED_FROM_OUTSIDE_DIST").unwrap();

    let dist_dir = outer.path().join("custom_dist");
    std::fs::create_dir_all(dist_dir.join("assets")).unwrap();
    std::fs::write(
        dist_dir.join("index.html"),
        "<!doctype html><html><head><script nonce=\"__CSP_NONCE__\" src=\"./assets/main.js\"></script></head><body>ok</body></html>",
    )
    .unwrap();
    std::fs::write(dist_dir.join("assets/main.js"), "console.log('bundle');").unwrap();

    #[cfg(unix)]
    let symlink_fn =
        |src: &std::path::Path, dst: &std::path::Path| std::os::unix::fs::symlink(src, dst);
    #[cfg(windows)]
    let symlink_fn =
        |src: &std::path::Path, dst: &std::path::Path| std::os::windows::fs::symlink_file(src, dst);

    let asset_symlink_ok = symlink_fn(&outside_secret, &dist_dir.join("assets/escaped.js")).is_ok();

    #[cfg(windows)]
    let junction_ok = {
        let outside_dir = outer.path().join("outside_dir");
        std::fs::create_dir_all(&outside_dir).unwrap();
        std::fs::write(
            outside_dir.join("junc_secret.js"),
            "PILOT_MASTER_KEY=LEAKED_FROM_OUTSIDE_DIST",
        )
        .unwrap();
        let junction_path = dist_dir.join("assets").join("junc");
        std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction_path.to_string_lossy(),
                &outside_dir.to_string_lossy(),
            ])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    };
    #[cfg(not(windows))]
    let junction_ok = false;

    let evil_index_dir = outer.path().join("evil_index_dist");
    std::fs::create_dir_all(&evil_index_dir).unwrap();
    if symlink_fn(&outside_secret, &evil_index_dir.join("index.html")).is_ok() {
        let res = EmbeddedSpa::new("/console", Some(evil_index_dir));
        assert!(
            matches!(res, Err(SpaError::MissingIndexHtml { .. })),
            "EmbeddedSpa::new must reject symlinked index.html escaping --dist-dir"
        );
    }

    let h = spawn_audit_harness(&outer, "audit_dist_dir").await;
    let spa = EmbeddedSpa::new("/console", Some(dist_dir)).unwrap();
    let app = build_app_with_spa(h.state.clone(), spa);

    // Valid custom dist asset works
    let ok_asset = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/console/assets/main.js")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(ok_asset.status(), StatusCode::OK);

    // Traversal probes against --dist-dir MUST all return 404 and never leak outside_secret
    let mut probes = vec![
        "/console/assets/../secret.env",
        "/console/assets/..%2fsecret.env",
        "/console/assets/%2e%2e/secret.env",
        "/console/assets/%2e%2e%5csecret.env",
        "/console/..%2fsecret.env",
        "/console/%2e%2e/secret.env",
    ];
    if asset_symlink_ok {
        probes.push("/console/assets/escaped.js");
    }
    if junction_ok {
        probes.push("/console/assets/junc/junc_secret.js");
    }

    for probe in probes {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(probe)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::NOT_FOUND,
            "expected 404 for --dist-dir traversal probe {probe}"
        );
        let body = String::from_utf8(
            resp.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(!body.contains("LEAKED_FROM_OUTSIDE_DIST"));
    }

    h.state.db.shutdown().await.unwrap();
}
