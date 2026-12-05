use std::fmt;
use std::path::{Component, Path as FsPath, PathBuf};

use axum::Router;
use axum::body::Body;
use axum::extract::{OriginalUri, Path};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine as _;
use rand::Rng as _;
use rust_embed::RustEmbed;

use crate::shared::config::DEFAULT_SITE_NAME;
use crate::shared::error::ApiError;

#[derive(RustEmbed)]
#[folder = "$PILOT_EMBED_DIR"]
struct EmbeddedDist;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpaError {
    MissingIndexHtml { hint: String },
    InvalidUtf8IndexHtml,
}

impl fmt::Display for SpaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingIndexHtml { hint } => write!(f, "{hint}"),
            Self::InvalidUtf8IndexHtml => write!(f, "dist/index.html is not valid UTF-8"),
        }
    }
}

impl std::error::Error for SpaError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpaRuntimeOptions {
    pub site_name: String,
    pub turnstile_site_key: Option<String>,
}

impl Default for SpaRuntimeOptions {
    fn default() -> Self {
        Self {
            site_name: DEFAULT_SITE_NAME.to_string(),
            turnstile_site_key: None,
        }
    }
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn replace_tokens_once(input: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;

    while cursor < input.len() {
        let rest = &input[cursor..];
        let mut earliest: Option<(usize, usize, &str)> = None;
        for &(needle, replacement) in replacements {
            if let Some(rel_pos) = rest.find(needle) {
                let replace_it = match earliest {
                    None => true,
                    Some((best_pos, best_len, _)) => {
                        rel_pos < best_pos || (rel_pos == best_pos && needle.len() > best_len)
                    }
                };
                if replace_it {
                    earliest = Some((rel_pos, needle.len(), replacement));
                }
            }
        }

        if let Some((rel_pos, needle_len, replacement)) = earliest {
            out.push_str(&rest[..rel_pos]);
            out.push_str(replacement);
            cursor += rel_pos + needle_len;
        } else {
            out.push_str(rest);
            break;
        }
    }

    out
}

#[derive(Clone, Debug)]
pub struct EmbeddedSpa {
    admin_path: String,
    dist_dir: Option<PathBuf>,
    rewritten_index_template: String,
    nonce_template_segments: Vec<String>,
    turnstile_enabled: bool,
}

impl EmbeddedSpa {
    pub fn new(admin_path: &str, dist_dir: Option<PathBuf>) -> Result<Self, SpaError> {
        Self::with_options(admin_path, dist_dir, SpaRuntimeOptions::default())
    }

    pub fn with_options(
        admin_path: &str,
        dist_dir: Option<PathBuf>,
        options: SpaRuntimeOptions,
    ) -> Result<Self, SpaError> {
        let normalized_admin = admin_path.trim_end_matches('/').to_string();

        let raw_index = match &dist_dir {
            Some(dir) => {
                let index_path = dir.join("index.html");
                let missing_err = || SpaError::MissingIndexHtml {
                    hint: format!(
                        "frontend bundle missing at '{}': run `npm --prefix web run build` before starting pilot-gate",
                        index_path.display()
                    ),
                };
                let canonical_base = std::fs::canonicalize(dir).map_err(|_| missing_err())?;
                let canonical_index =
                    std::fs::canonicalize(&index_path).map_err(|_| missing_err())?;
                if !canonical_index.starts_with(&canonical_base) || !canonical_index.is_file() {
                    return Err(missing_err());
                }
                std::fs::read(&canonical_index).map_err(|_| missing_err())?
            }
            None => EmbeddedDist::get("index.html")
                .map(|file| file.data.into_owned())
                .ok_or_else(|| SpaError::MissingIndexHtml {
                    hint: "embedded web/dist/index.html is missing: run `npm --prefix web run build` and recompile".to_string(),
                })?,
        };

        let index_str = String::from_utf8(raw_index).map_err(|_| SpaError::InvalidUtf8IndexHtml)?;
        let escaped_site_name = escape_html(if options.site_name.trim().is_empty() {
            DEFAULT_SITE_NAME
        } else {
            options.site_name.trim()
        });
        let escaped_turnstile_key = options
            .turnstile_site_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(escape_html);
        let turnstile_enabled = escaped_turnstile_key.is_some();

        let assets_dq = format!("\"{normalized_admin}/assets/");
        let assets_sq = format!("'{normalized_admin}/assets/");
        let favicon_dq = format!("\"{normalized_admin}/favicon.svg\"");
        let favicon_sq = format!("'{normalized_admin}/favicon.svg'");
        let turnstile_val = escaped_turnstile_key.as_deref().unwrap_or("");
        let replacements = [
            ("\"./assets/", assets_dq.as_str()),
            ("'./assets/", assets_sq.as_str()),
            ("\"./favicon.svg\"", favicon_dq.as_str()),
            ("'./favicon.svg'", favicon_sq.as_str()),
            ("__ADMIN_PATH__", normalized_admin.as_str()),
            ("__SITE_NAME__", escaped_site_name.as_str()),
            ("__TURNSTILE_SITE_KEY__", turnstile_val),
        ];

        // Split on __CSP_NONCE__ BEFORE single-pass substitution so literal placeholders inside
        // PILOT_SITE_NAME (e.g. "__CSP_NONCE__" or "__TURNSTILE_SITE_KEY__") are never rewritten.
        let nonce_template_segments: Vec<String> = index_str
            .split("__CSP_NONCE__")
            .map(|seg| replace_tokens_once(seg, &replacements))
            .collect();
        let rewritten_index_template = nonce_template_segments.join("__CSP_NONCE__");

        Ok(Self {
            admin_path: normalized_admin,
            dist_dir,
            rewritten_index_template,
            nonce_template_segments,
            turnstile_enabled,
        })
    }

    pub fn admin_path(&self) -> &str {
        &self.admin_path
    }

    pub fn dist_dir(&self) -> Option<&PathBuf> {
        self.dist_dir.as_ref()
    }

    pub fn template(&self) -> &str {
        &self.rewritten_index_template
    }

    pub fn into_router(self) -> Router {
        self.console_router(Router::new())
    }

    pub fn console_router<S>(&self, api_router: Router<S>) -> Router<S>
    where
        S: Clone + Send + Sync + 'static,
    {
        let spa_index = self.clone();
        let spa_assets = self.clone();
        let spa_fallback = self.clone();

        let api_with_404 = api_router.fallback(api_not_found_handler);

        let inner = Router::new()
            .route(
                "/",
                get(move |OriginalUri(uri): OriginalUri| {
                    let spa = spa_index.clone();
                    async move {
                        if has_raw_uri_traversal(uri.path()) {
                            StatusCode::NOT_FOUND.into_response()
                        } else {
                            spa.render_index_response()
                        }
                    }
                }),
            )
            .route(
                "/assets/{*path}",
                get(
                    move |OriginalUri(uri): OriginalUri, Path(asset_path): Path<String>| {
                        let spa = spa_assets.clone();
                        async move {
                            if has_raw_uri_traversal(uri.path()) {
                                return StatusCode::NOT_FOUND.into_response();
                            }
                            let full_rel = format!("assets/{asset_path}");
                            spa.serve_static_file(&full_rel, true)
                        }
                    },
                ),
            )
            .nest("/api", api_with_404)
            .fallback(move |method: Method, OriginalUri(uri): OriginalUri| {
                let spa = spa_fallback.clone();
                async move { spa.handle_subpath_fallback(method, uri.path()) }
            });

        let spa_trailing_slash = self.clone();
        let trailing_slash_route = format!("{}/", self.admin_path);

        Router::new()
            .route(
                &trailing_slash_route,
                get(move |OriginalUri(uri): OriginalUri| {
                    let spa = spa_trailing_slash.clone();
                    async move {
                        if has_raw_uri_traversal(uri.path()) {
                            StatusCode::NOT_FOUND.into_response()
                        } else {
                            spa.render_index_response()
                        }
                    }
                }),
            )
            .nest(&self.admin_path, inner)
    }

    fn handle_subpath_fallback(&self, method: Method, raw_uri_path: &str) -> Response {
        let stripped = raw_uri_path
            .strip_prefix(&self.admin_path)
            .unwrap_or(raw_uri_path);
        let trimmed = stripped.trim_start_matches('/');

        if trimmed == "api" || trimmed.starts_with("api/") {
            return ApiError::not_found(format!("API endpoint '{raw_uri_path}' not found"))
                .into_response();
        }

        if has_raw_uri_traversal(raw_uri_path) {
            return StatusCode::NOT_FOUND.into_response();
        }

        if trimmed == "assets" || trimmed.starts_with("assets/") {
            return StatusCode::NOT_FOUND.into_response();
        }

        if method != Method::GET && method != Method::HEAD {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }

        if !trimmed.is_empty() && !trimmed.contains('/') && trimmed != "index.html" {
            let static_resp = self.serve_static_file(trimmed, false);
            if static_resp.status() == StatusCode::OK {
                return static_resp;
            }
        }

        self.render_index_response()
    }

    fn render_index_response(&self) -> Response {
        let mut nonce_bytes = [0_u8; 16];
        rand::rng().fill(&mut nonce_bytes);
        let nonce = base64::engine::general_purpose::STANDARD.encode(nonce_bytes);

        let html = self.nonce_template_segments.join(&nonce);
        let csp = if self.turnstile_enabled {
            format!(
                "default-src 'self'; script-src 'nonce-{nonce}' https://challenges.cloudflare.com; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self' https://challenges.cloudflare.com; frame-src https://challenges.cloudflare.com; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
            )
        } else {
            format!(
                "default-src 'self'; script-src 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
            )
        };

        let mut resp = Response::new(Body::from(html));
        *resp.status_mut() = StatusCode::OK;
        let headers = resp.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        if let Ok(csp_val) = HeaderValue::from_str(&csp) {
            headers.insert(header::CONTENT_SECURITY_POLICY, csp_val);
        }
        headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        headers.insert(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        );
        headers.insert(
            header::HeaderName::from_static("x-robots-tag"),
            HeaderValue::from_static("noindex, nofollow"),
        );
        resp
    }

    fn serve_static_file(&self, rel_path: &str, immutable: bool) -> Response {
        let Some(clean_rel) = sanitize_rel_path(rel_path) else {
            return StatusCode::NOT_FOUND.into_response();
        };

        let Some(bytes) = self.load_file_bytes(&clean_rel) else {
            return StatusCode::NOT_FOUND.into_response();
        };

        let mime = mime_guess::from_path(&clean_rel).first_or_octet_stream();
        let mut resp = Response::new(Body::from(bytes));
        *resp.status_mut() = StatusCode::OK;
        let headers = resp.headers_mut();
        if let Ok(ct_val) = HeaderValue::from_str(mime.as_ref()) {
            headers.insert(header::CONTENT_TYPE, ct_val);
        }
        headers.insert(
            header::CACHE_CONTROL,
            if immutable {
                HeaderValue::from_static("public, max-age=31536000, immutable")
            } else {
                HeaderValue::from_static("public, max-age=3600")
            },
        );
        headers.insert(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
        resp
    }

    fn load_file_bytes(&self, clean_rel: &str) -> Option<Vec<u8>> {
        if let Some(dir) = &self.dist_dir {
            let canonical_base = std::fs::canonicalize(dir).ok()?;
            let candidate = canonical_base.join(clean_rel);
            let canonical_file = std::fs::canonicalize(candidate).ok()?;
            if !canonical_file.starts_with(&canonical_base) || !canonical_file.is_file() {
                return None;
            }
            std::fs::read(canonical_file).ok()
        } else {
            EmbeddedDist::get(clean_rel).map(|f| f.data.into_owned())
        }
    }
}

async fn api_not_found_handler(OriginalUri(uri): OriginalUri) -> Response {
    ApiError::not_found(format!("API endpoint '{}' not found", uri.path())).into_response()
}

fn has_raw_uri_traversal(raw_path: &str) -> bool {
    if raw_path.contains("..") || raw_path.contains('\\') || raw_path.contains('\0') {
        return true;
    }
    let lower = raw_path.to_ascii_lowercase();
    lower.contains("%2e") || lower.contains("%5c") || lower.contains("%2f") || lower.contains("%00")
}

fn sanitize_rel_path(rel_path: &str) -> Option<String> {
    if rel_path.is_empty()
        || rel_path.starts_with('/')
        || rel_path.contains('\\')
        || rel_path.contains('\0')
        || rel_path.contains("..")
    {
        return None;
    }

    let mut segments = Vec::new();
    for comp in FsPath::new(rel_path).components() {
        match comp {
            Component::Normal(seg) => {
                let seg_str = seg.to_str()?;
                if seg_str.is_empty() || seg_str == "." || seg_str == ".." {
                    return None;
                }
                segments.push(seg_str);
            }
            _ => return None,
        }
    }

    if segments.is_empty() {
        None
    } else {
        Some(segments.join("/"))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::fs;

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use http_body_util::BodyExt;
    use tempfile::TempDir;
    use tower::ServiceExt;

    use super::*;

    #[test]
    fn fails_fast_with_build_command_when_index_html_missing() {
        let empty_dir = TempDir::new().unwrap();
        let err = EmbeddedSpa::new("/console", Some(empty_dir.path().to_path_buf())).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("npm --prefix web run build"),
            "error should guide operator to build frontend, got: {msg}"
        );
    }

    fn create_test_file_symlink(
        original: &std::path::Path,
        link: &std::path::Path,
    ) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(original, link)
        }
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(original, link)
        }
    }

    #[tokio::test]
    async fn dist_dir_rejects_out_of_root_symlinks_for_both_index_and_static_assets() {
        let outer = TempDir::new().unwrap();
        let secret_file = outer.path().join("outside_secret.txt");
        fs::write(&secret_file, "SENSITIVE_HOST_SECRET_9911").unwrap();

        let evil_index_dist = outer.path().join("dist_evil_index");
        fs::create_dir_all(&evil_index_dist).unwrap();

        if create_test_file_symlink(&secret_file, &evil_index_dist.join("index.html")).is_ok() {
            let err = EmbeddedSpa::new("/console", Some(evil_index_dist)).unwrap_err();
            assert!(matches!(err, SpaError::MissingIndexHtml { .. }));
        }

        let asset_dist = outer.path().join("dist_evil_asset");
        fs::create_dir_all(asset_dist.join("assets")).unwrap();
        fs::write(
            asset_dist.join("index.html"),
            "<!doctype html><html><head><script nonce=\"__CSP_NONCE__\" src=\"./assets/ok.js\"></script></head><body></body></html>",
        )
        .unwrap();
        fs::write(asset_dist.join("assets/ok.js"), "console.log(1);").unwrap();

        let symlink_created =
            create_test_file_symlink(&secret_file, &asset_dist.join("assets/leak.js")).is_ok()
                && create_test_file_symlink(&secret_file, &asset_dist.join("leak.txt")).is_ok();

        let spa = EmbeddedSpa::new("/console", Some(asset_dist)).unwrap();
        let app = spa.into_router();

        if symlink_created {
            for uri in ["/console/assets/leak.js", "/console/leak.txt"] {
                let resp = app
                    .clone()
                    .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                    .await
                    .unwrap();
                let body = String::from_utf8(
                    resp.into_body()
                        .collect()
                        .await
                        .unwrap()
                        .to_bytes()
                        .to_vec(),
                )
                .unwrap();
                assert!(
                    !body.contains("SENSITIVE_HOST_SECRET_9911"),
                    "must never serve out-of-root symlink content on {uri}"
                );
            }
        }
    }

    #[tokio::test]
    async fn injects_unique_nonce_everywhere_rewrites_subpath_and_sets_strict_csp() {
        let dist = TempDir::new().unwrap();
        fs::create_dir_all(dist.path().join("assets")).unwrap();
        fs::write(
            dist.path().join("index.html"),
            r#"<!doctype html>
<html>
<head>
  <meta name="app-admin-base" content="__ADMIN_PATH__" />
  <link rel="icon" href="./favicon.svg" />
  <script nonce="__CSP_NONCE__">window.__BOOT__ = "__ADMIN_PATH__";</script>
  <link rel="stylesheet" nonce="__CSP_NONCE__" href="./assets/app.css" />
  <script type="module" nonce="__CSP_NONCE__" src="./assets/app.js"></script>
</head>
<body></body>
</html>"#,
        )
        .unwrap();
        fs::write(dist.path().join("assets/app.js"), "console.log('ok');").unwrap();
        fs::write(dist.path().join("assets/app.css"), "body{margin:0}").unwrap();
        fs::write(dist.path().join("favicon.svg"), "<svg></svg>").unwrap();

        let spa = EmbeddedSpa::new("/panel", Some(dist.path().to_path_buf())).unwrap();
        let app = spa.into_router();

        // Test /panel, /panel/, and /panel/keys all return 200 HTML with distinct per-request nonces
        let mut seen_nonces = Vec::new();
        for uri in ["/panel", "/panel/", "/panel/keys"] {
            let resp = app
                .clone()
                .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK, "failed on URI {uri}");

            let headers = resp.headers().clone();
            let csp = headers
                .get("content-security-policy")
                .unwrap()
                .to_str()
                .unwrap();

            // Strict CSP invariant: script-src MUST NOT contain 'self'
            let script_src = csp
                .split(';')
                .map(str::trim)
                .find(|d| d.starts_with("script-src "))
                .unwrap();
            assert!(
                !script_src.contains("'self'"),
                "script-src must never contain 'self': {csp}"
            );

            let nonce = script_src
                .strip_prefix("script-src 'nonce-")
                .and_then(|s| s.strip_suffix('\''))
                .unwrap()
                .to_string();
            let decoded_nonce =
                base64::Engine::decode(&base64::engine::general_purpose::STANDARD, &nonce).unwrap();
            assert_eq!(decoded_nonce.len(), 16);

            assert_eq!(
                csp,
                format!(
                    "default-src 'self'; script-src 'nonce-{nonce}'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; connect-src 'self'; frame-ancestors 'none'; base-uri 'self'; form-action 'self'"
                )
            );
            assert_eq!(headers.get("cache-control").unwrap(), "no-store");
            assert_eq!(headers.get("x-frame-options").unwrap(), "DENY");
            assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
            assert_eq!(headers.get("referrer-policy").unwrap(), "no-referrer");
            assert_eq!(headers.get("x-robots-tag").unwrap(), "noindex, nofollow");

            let body_bytes = resp.into_body().collect().await.unwrap().to_bytes();
            let html = String::from_utf8(body_bytes.to_vec()).unwrap();
            assert!(
                !html.contains("__CSP_NONCE__"),
                "residual __CSP_NONCE__ found"
            );
            assert!(
                !html.contains("__ADMIN_PATH__"),
                "residual __ADMIN_PATH__ found"
            );
            assert!(!html.contains("\"./assets/"), "residual ./assets/ found");
            assert!(
                !html.contains("\"./favicon.svg\""),
                "residual ./favicon.svg found"
            );
            assert!(html.contains("content=\"/panel\""));
            assert!(html.contains("href=\"/panel/favicon.svg\""));
            assert!(html.contains("href=\"/panel/assets/app.css\""));
            assert!(html.contains("src=\"/panel/assets/app.js\""));
            assert_eq!(
                html.matches(&format!("nonce=\"{nonce}\"")).count(),
                3,
                "all 3 nonce attributes must be replaced"
            );

            seen_nonces.push(nonce);
        }
        assert_ne!(seen_nonces[0], seen_nonces[1]);
        assert_ne!(seen_nonces[1], seen_nonces[2]);

        // Root static file /panel/favicon.svg should also load as SVG 200
        let fav_resp = app
            .oneshot(
                Request::builder()
                    .uri("/panel/favicon.svg")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fav_resp.status(), StatusCode::OK);
        assert!(
            fav_resp
                .headers()
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap()
                .contains("svg")
        );
    }

    #[tokio::test]
    async fn serves_embedded_dist_assets_and_blocks_path_traversal_and_unknown_api() {
        // Uses default rust-embed `web/dist` (no disk override)
        let spa = EmbeddedSpa::new("/console", None).unwrap();
        let app = spa.into_router();

        // Valid hashed JS asset from embedded web/dist/assets/*.js
        let embedded_js = EmbeddedDist::iter()
            .find(|p| p.starts_with("assets/") && p.ends_with(".js"))
            .expect("expected at least one .js bundle in embedded web/dist/assets");
        let js_uri = format!("/console/{embedded_js}");
        let js_resp = app
            .clone()
            .oneshot(Request::builder().uri(&js_uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(js_resp.status(), StatusCode::OK);
        assert_eq!(
            js_resp.headers().get("cache-control").unwrap(),
            "public, max-age=31536000, immutable"
        );
        assert_eq!(
            js_resp.headers().get("x-content-type-options").unwrap(),
            "nosniff"
        );
        let ct = js_resp
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap();
        assert!(
            ct.contains("javascript"),
            "expected javascript content-type, got {ct}"
        );

        // Path traversal attempts (literal .., backslash, percent-encoded .. and \, missing asset) -> 404
        for malicious_uri in [
            "/console/assets/../index.html",
            "/console/assets/..%2f..%2fCargo.toml",
            "/console/assets/%2e%2e/index.html",
            "/console/assets/%2e%2e%5cCargo.toml",
            "/console/assets/sub%5cfile.js",
            "/console/assets/does-not-exist.js",
        ] {
            let resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(malicious_uri)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::NOT_FOUND,
                "expected 404 for {malicious_uri}, got {}",
                resp.status()
            );
        }

        // Unmatched /console/api/* MUST return JSON 404 NOT_FOUND, never SPA HTML
        let api_404 = app
            .oneshot(
                Request::builder()
                    .uri("/console/api/unknown/endpoint")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(api_404.status(), StatusCode::NOT_FOUND);
        let body = api_404.into_body().collect().await.unwrap().to_bytes();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["error"]["code"], "NOT_FOUND");
    }

    #[tokio::test]
    async fn injects_escaped_site_name_and_conditional_turnstile_csp() {
        let dist = tempfile::tempdir().unwrap();
        let html = r#"<!doctype html><html><head>
<meta name="app-admin-base" content="__ADMIN_PATH__" />
<meta name="app-site-name" content="__SITE_NAME__" />
<meta name="app-turnstile-site-key" content="__TURNSTILE_SITE_KEY__" />
<title>__SITE_NAME__</title>
</head><body><script type="module" src="./assets/app.js" nonce="__CSP_NONCE__"></script></body></html>"#;
        std::fs::write(dist.path().join("index.html"), html).unwrap();

        // 1. Turnstile disabled: strict CSP unchanged, site_name escaped
        let spa_off = EmbeddedSpa::with_options(
            "/console",
            Some(dist.path().to_path_buf()),
            SpaRuntimeOptions {
                site_name: "Yuara <API> & \"Gate\"".to_string(),
                turnstile_site_key: None,
            },
        )
        .unwrap();
        let resp_off = spa_off
            .into_router()
            .oneshot(
                Request::builder()
                    .uri("/console/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_off.status(), StatusCode::OK);
        let csp_off = resp_off
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(!csp_off.contains("challenges.cloudflare.com"));
        assert!(!csp_off.contains("script-src 'self'"));
        let body_off = String::from_utf8(
            resp_off
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body_off.contains(r#"content="Yuara &lt;API&gt; &amp; &quot;Gate&quot;""#));
        assert!(body_off.contains(r#"<title>Yuara &lt;API&gt; &amp; &quot;Gate&quot;</title>"#));
        assert!(body_off.contains(r#"name="app-turnstile-site-key" content="""#));

        // 2. Turnstile enabled: CSP allows challenges.cloudflare.com without relaxing script-src to 'self'
        let spa_on = EmbeddedSpa::with_options(
            "/console",
            Some(dist.path().to_path_buf()),
            SpaRuntimeOptions {
                site_name: "Yuara API".to_string(),
                turnstile_site_key: Some("0x4AAAAAAA_TestKey".to_string()),
            },
        )
        .unwrap();
        let resp_on = spa_on
            .into_router()
            .oneshot(
                Request::builder()
                    .uri("/console/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp_on.status(), StatusCode::OK);
        let csp_on = resp_on
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(csp_on.contains("script-src 'nonce-"));
        assert!(csp_on.contains("https://challenges.cloudflare.com"));
        assert!(csp_on.contains("frame-src https://challenges.cloudflare.com"));
        assert!(!csp_on.contains("script-src 'self'"));
        let body_on = String::from_utf8(
            resp_on
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(body_on.contains(r#"name="app-site-name" content="Yuara API""#));
        assert!(body_on.contains(r#"name="app-turnstile-site-key" content="0x4AAAAAAA_TestKey""#));
    }

    #[tokio::test]
    async fn site_name_containing_template_placeholders_is_not_double_replaced() {
        let dist = tempfile::tempdir().unwrap();
        let html = r#"<!doctype html><html><head>
<meta name="app-admin-base" content="__ADMIN_PATH__" />
<meta name="app-site-name" content="__SITE_NAME__" />
<meta name="app-turnstile-site-key" content="__TURNSTILE_SITE_KEY__" />
<title>__SITE_NAME__</title>
</head><body><script type="module" src="./assets/app.js" nonce="__CSP_NONCE__"></script></body></html>"#;
        std::fs::write(dist.path().join("index.html"), html).unwrap();

        let tricky_name = "Brand __CSP_NONCE__ __TURNSTILE_SITE_KEY__ __ADMIN_PATH__";
        let spa = EmbeddedSpa::with_options(
            "/console",
            Some(dist.path().to_path_buf()),
            SpaRuntimeOptions {
                site_name: tricky_name.to_string(),
                turnstile_site_key: Some("0x4AAAAAAA_RealKey".to_string()),
            },
        )
        .unwrap();

        let resp = spa
            .into_router()
            .oneshot(
                Request::builder()
                    .uri("/console/")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let csp = resp
            .headers()
            .get(header::CONTENT_SECURITY_POLICY)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let nonce = csp
            .split("script-src 'nonce-")
            .nth(1)
            .and_then(|s| s.split('\'').next())
            .unwrap()
            .to_string();
        let body = String::from_utf8(
            resp.into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();

        assert!(
            body.contains(&format!("<title>{tricky_name}</title>")),
            "site_name placeholder literals were double-replaced in title: {body}"
        );
        assert!(
            body.contains(&format!(
                r#"<meta name="app-site-name" content="{tricky_name}" />"#
            )),
            "site_name placeholder literals were double-replaced in meta: {body}"
        );
        assert!(
            body.contains(&format!(r#"nonce="{nonce}""#)),
            "real script nonce must still be injected: {body}"
        );
        // The per-request random nonce MUST appear ONLY in the real script tag, NEVER leaked into site_name!
        assert_eq!(body.matches(&nonce).count(), 1);
    }
}
