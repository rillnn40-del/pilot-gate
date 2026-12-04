use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::{OriginalUri, State};
use axum::http::{HeaderName, HeaderValue, Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tokio::sync::broadcast;
use tower_http::request_id::{
    MakeRequestId, PropagateRequestIdLayer, RequestId, SetRequestIdLayer,
};
use tower_http::sensitive_headers::{
    SetSensitiveRequestHeadersLayer, SetSensitiveResponseHeadersLayer,
};
use tower_http::trace::TraceLayer;

use crate::shared::config::AppConfig;
use crate::shared::db::DbPools;
use crate::shared::embedded_spa::{EmbeddedSpa, SpaError};
use crate::shared::error::{
    OpenAiError, extract_request_id, generate_request_id, now_ms, scope_request_id,
};

#[derive(Clone, Debug)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: DbPools,
    pub http_client: reqwest::Client,
    pub auth_limiter: crate::features::auth::AuthRateLimiter,
    pub rate_limiter: crate::features::keys::KeyRateLimiter,
    pub router_state: crate::features::channels::ChannelRouterState,
    pub live_hub: crate::features::observability::LiveTrafficHub,
    pub shutting_down: Arc<AtomicBool>,
    pub shutdown_tx: broadcast::Sender<()>,
}

impl AppState {
    pub fn new(config: AppConfig, db: DbPools) -> Result<Self, reqwest::Error> {
        let (shutdown_tx, _) = broadcast::channel(32);
        let http_client =
            crate::shared::ssrf::build_ssrf_safe_http_client(config.allow_private_upstream)?;
        Ok(Self {
            config: Arc::new(config),
            db,
            http_client,
            auth_limiter: crate::features::auth::AuthRateLimiter::new(),
            rate_limiter: crate::features::keys::KeyRateLimiter::new(),
            router_state: crate::features::channels::ChannelRouterState::new(),
            live_hub: crate::features::observability::LiveTrafficHub::new(),
            shutting_down: Arc::new(AtomicBool::new(false)),
            shutdown_tx,
        })
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down.load(Ordering::SeqCst)
    }

    pub fn initiate_shutdown(&self) {
        self.shutting_down.store(true, Ordering::SeqCst);
        let _ = self.shutdown_tx.send(());
    }

    pub fn subscribe_shutdown(&self) -> broadcast::Receiver<()> {
        self.shutdown_tx.subscribe()
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PilotMakeRequestId;

impl MakeRequestId for PilotMakeRequestId {
    fn make_request_id<B>(&mut self, _request: &Request<B>) -> Option<RequestId> {
        let id = generate_request_id();
        HeaderValue::from_str(&id).ok().map(RequestId::new)
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HealthzPayload {
    status: &'static str,
    server_now_ms: i64,
}

async fn root_redirect_handler(State(state): State<AppState>) -> Response {
    let target = format!("{}/", state.config.admin_path.trim_end_matches('/'));
    let Ok(location) = HeaderValue::from_str(&target) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };

    let mut resp = Response::new(axum::body::Body::empty());
    *resp.status_mut() = StatusCode::TEMPORARY_REDIRECT;
    let headers = resp.headers_mut();
    headers.insert(header::LOCATION, location);
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn healthz_handler(State(state): State<AppState>) -> Response {
    let (status_code, label) = if state.is_shutting_down() {
        (StatusCode::SERVICE_UNAVAILABLE, "shutting_down")
    } else {
        (StatusCode::OK, "ok")
    };

    let mut resp = Json(HealthzPayload {
        status: label,
        server_now_ms: now_ms(),
    })
    .into_response();
    *resp.status_mut() = status_code;
    let headers = resp.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn v1_not_found_handler(OriginalUri(uri): OriginalUri) -> Response {
    OpenAiError::new(
        StatusCode::NOT_FOUND,
        "invalid_request_error",
        "not_found",
        format!("Unknown endpoint '{}'", uri.path()),
    )
    .into_response()
}

async fn control_plane_security_middleware(req: Request<axum::body::Body>, next: Next) -> Response {
    if let Err(mut csrf_err) =
        crate::features::auth::verify_csrf_headers(req.method(), req.headers(), None)
    {
        if let Some(req_id) = extract_request_id(req.extensions()) {
            csrf_err = csrf_err.with_request_id(req_id);
        }
        return csrf_err.into_response();
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert_with(|| HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("x-robots-tag"),
        HeaderValue::from_static("noindex, nofollow"),
    );
    resp
}

fn control_plane_api_router() -> Router<AppState> {
    // Slices 1-6 mount auth, billing, keys, channels, and observability endpoints here.
    Router::new()
        .merge(crate::features::auth::router())
        .merge(crate::features::billing::router())
        .merge(crate::features::keys::router())
        .merge(crate::features::channels::router())
        .merge(crate::features::observability::router())
        .layer(middleware::from_fn(control_plane_security_middleware))
}

fn data_plane_v1_router() -> Router<AppState> {
    // Slice 5 mounts `/models` and `/chat/completions` here.
    Router::new()
        .merge(crate::features::proxy::router())
        .fallback(v1_not_found_handler)
}

async fn scope_request_id_middleware(req: Request<axum::body::Body>, next: Next) -> Response {
    if let Some(req_id) = extract_request_id(req.extensions()) {
        scope_request_id(req_id, next.run(req)).await
    } else {
        next.run(req).await
    }
}

pub fn build_app(state: AppState) -> Result<Router, SpaError> {
    let spa = EmbeddedSpa::new(&state.config.admin_path, state.config.dist_dir.clone())?;
    Ok(build_app_with_spa(state, spa))
}

pub fn build_app_with_spa(state: AppState, spa: EmbeddedSpa) -> Router {
    let console_router = spa.console_router(control_plane_api_router());

    Router::new()
        .route("/", get(root_redirect_handler))
        .route("/healthz", get(healthz_handler))
        .nest("/v1", data_plane_v1_router())
        .merge(console_router)
        .with_state(state)
        .layer(middleware::from_fn(scope_request_id_middleware))
        .layer(TraceLayer::new_for_http())
        .layer(SetSensitiveResponseHeadersLayer::new(std::iter::once(
            header::SET_COOKIE,
        )))
        .layer(SetSensitiveRequestHeadersLayer::new([
            header::AUTHORIZATION,
            header::COOKIE,
            HeaderName::from_static("x-api-key"),
            HeaderName::from_static("x-csrf-token"),
        ]))
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(PilotMakeRequestId))
}
