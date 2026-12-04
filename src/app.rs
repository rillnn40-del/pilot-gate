use std::future::IntoFuture as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::{OriginalUri, State};
use axum::http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::Serialize;
use tokio::sync::broadcast;
use tower_http::cors::{Any, CorsLayer};
use tower_http::request_id::{
    MakeRequestId, PropagateRequestIdLayer, RequestId, SetRequestIdLayer,
};
use tower_http::sensitive_headers::{
    SetSensitiveRequestHeadersLayer, SetSensitiveResponseHeadersLayer,
};
use tower_http::trace::TraceLayer;

use crate::shared::config::AppConfig;
use crate::shared::db::DbPools;
use crate::shared::embedded_spa::{EmbeddedSpa, SpaError, SpaRuntimeOptions};
use crate::shared::error::{
    AnthropicError, OpenAiError, extract_request_id, generate_request_id, now_ms, scope_request_id,
};

#[derive(Debug, Default)]
struct SettlementTrackerInner {
    active: AtomicUsize,
    idle_notify: tokio::sync::Notify,
}

#[derive(Clone, Debug, Default)]
pub struct SettlementTracker {
    inner: Arc<SettlementTrackerInner>,
}

#[derive(Debug)]
pub struct SettlementTaskGuard {
    inner: Arc<SettlementTrackerInner>,
}

impl Drop for SettlementTaskGuard {
    fn drop(&mut self) {
        if self.inner.active.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.inner.idle_notify.notify_waiters();
        }
    }
}

impl SettlementTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn track(&self) -> SettlementTaskGuard {
        self.inner.active.fetch_add(1, Ordering::AcqRel);
        SettlementTaskGuard {
            inner: Arc::clone(&self.inner),
        }
    }

    pub fn active_count(&self) -> usize {
        self.inner.active.load(Ordering::Acquire)
    }

    pub async fn wait_idle(&self, timeout: Duration) -> bool {
        let wait_fut = async {
            loop {
                let notified = self.inner.idle_notify.notified();
                tokio::pin!(notified);
                notified.as_mut().enable();
                if self.inner.active.load(Ordering::Acquire) == 0 {
                    return;
                }
                notified.await;
            }
        };
        tokio::time::timeout(timeout, wait_fut).await.is_ok()
    }
}

#[derive(Clone, Debug)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub db: DbPools,
    pub http_client: reqwest::Client,
    pub proxied_http_client: Option<reqwest::Client>,
    pub auth_limiter: crate::features::auth::AuthRateLimiter,
    pub rate_limiter: crate::features::keys::KeyRateLimiter,
    pub inflight_limiter: crate::features::keys::UserInFlightLimiter,
    pub router_state: crate::features::channels::ChannelRouterState,
    pub live_hub: crate::features::observability::LiveTrafficHub,
    pub settlement_tracker: SettlementTracker,
    pub turnstile_verify_url: String,
    pub shutting_down: Arc<AtomicBool>,
    pub shutdown_tx: broadcast::Sender<()>,
    force_close_tx: tokio::sync::watch::Sender<bool>,
}

impl AppState {
    pub fn new(config: AppConfig, db: DbPools) -> Result<Self, reqwest::Error> {
        let (shutdown_tx, _) = broadcast::channel(32);
        let (force_close_tx, _) = tokio::sync::watch::channel(false);
        let http_client =
            crate::shared::ssrf::build_ssrf_safe_http_client(config.allow_private_upstream)?;
        let proxied_http_client = match config.outbound_proxy.as_deref() {
            Some(proxy_url) => Some(crate::shared::ssrf::build_ssrf_safe_proxied_http_client(
                config.allow_private_upstream,
                proxy_url,
            )?),
            None => None,
        };
        Ok(Self {
            config: Arc::new(config),
            db,
            http_client,
            proxied_http_client,
            auth_limiter: crate::features::auth::AuthRateLimiter::new(),
            rate_limiter: crate::features::keys::KeyRateLimiter::new(),
            inflight_limiter: crate::features::keys::UserInFlightLimiter::new(),
            router_state: crate::features::channels::ChannelRouterState::new(),
            live_hub: crate::features::observability::LiveTrafficHub::new(),
            settlement_tracker: SettlementTracker::new(),
            turnstile_verify_url: crate::features::auth::DEFAULT_TURNSTILE_VERIFY_URL.to_string(),
            shutting_down: Arc::new(AtomicBool::new(false)),
            shutdown_tx,
            force_close_tx,
        })
    }

    pub fn with_turnstile_verify_url(mut self, url: impl Into<String>) -> Self {
        self.turnstile_verify_url = url.into();
        self
    }

    pub fn trigger_force_close_streams(&self) {
        let _ = self.force_close_tx.send_replace(true);
    }

    pub fn subscribe_force_close_streams(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
        let mut rx = self.force_close_tx.subscribe();
        Box::pin(async move {
            if *rx.borrow_and_update() {
                return;
            }
            let _ = rx.changed().await;
        })
    }

    pub fn outbound_http_client(&self, use_outbound_proxy: bool) -> &reqwest::Client {
        if use_outbound_proxy && let Some(ref proxied) = self.proxied_http_client {
            proxied
        } else {
            &self.http_client
        }
    }

    pub fn track_settlement(&self) -> SettlementTaskGuard {
        self.settlement_tracker.track()
    }

    pub async fn wait_for_settlements(&self, timeout: Duration) -> bool {
        self.settlement_tracker.wait_idle(timeout).await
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
    let path = uri.path();
    if path.starts_with("/v1/messages") || path.starts_with("/messages") {
        return AnthropicError::not_found(format!("Unknown endpoint '{path}'")).into_response();
    }
    OpenAiError::new(
        StatusCode::NOT_FOUND,
        "invalid_request_error",
        "not_found",
        format!("Unknown endpoint '{path}'"),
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
    let cors = CorsLayer::new()
        .allow_origin(Any)
        .allow_methods([Method::GET, Method::POST, Method::OPTIONS])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::ACCEPT,
            HeaderName::from_static("x-requested-with"),
            HeaderName::from_static("x-api-key"),
            HeaderName::from_static("anthropic-version"),
            HeaderName::from_static("anthropic-beta"),
        ])
        .expose_headers([
            HeaderName::from_static("x-request-id"),
            header::RETRY_AFTER,
            header::CONTENT_TYPE,
        ])
        .max_age(Duration::from_secs(86_400));

    Router::new()
        .merge(crate::features::proxy::router())
        .fallback(v1_not_found_handler)
        .layer(cors)
}

async fn scope_request_id_middleware(req: Request<axum::body::Body>, next: Next) -> Response {
    if let Some(req_id) = extract_request_id(req.extensions()) {
        scope_request_id(req_id, next.run(req)).await
    } else {
        next.run(req).await
    }
}

pub fn build_app(state: AppState) -> Result<Router, SpaError> {
    let spa = EmbeddedSpa::with_options(
        &state.config.admin_path,
        state.config.dist_dir.clone(),
        SpaRuntimeOptions {
            site_name: state.config.site_name.clone(),
            turnstile_site_key: state.config.turnstile_site_key.clone(),
        },
    )?;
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

const MAINTENANCE_INITIAL_DELAY: Duration = Duration::from_secs(30);
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(15 * 60);
const MAINTENANCE_BATCH_LIMIT: u32 = 500;
const MAINTENANCE_MAX_BATCHES_PER_CYCLE: usize = 10;
const MAINTENANCE_INTER_BATCH_YIELD: Duration = Duration::from_millis(50);
const MS_PER_DAY: i64 = 86_400_000;

pub async fn run_maintenance_cycle(
    state: &AppState,
    now_ms: i64,
) -> Result<(u64, u64), crate::shared::error::ApiError> {
    let mut total_sessions = 0_u64;
    for batch_idx in 0..MAINTENANCE_MAX_BATCHES_PER_CYCLE {
        if state.is_shutting_down() {
            break;
        }
        let deleted = crate::features::auth::prune_expired_sessions_batch(
            &state.db,
            now_ms,
            MAINTENANCE_BATCH_LIMIT,
        )
        .await?;
        total_sessions = total_sessions.saturating_add(deleted);
        if deleted < u64::from(MAINTENANCE_BATCH_LIMIT) {
            break;
        }
        if batch_idx + 1 < MAINTENANCE_MAX_BATCHES_PER_CYCLE && !state.is_shutting_down() {
            tokio::time::sleep(MAINTENANCE_INTER_BATCH_YIELD).await;
        }
    }

    let mut total_logs = 0_u64;
    let retention_days = state.config.log_retention_days;
    if retention_days > 0 {
        let retention_ms = i64::from(retention_days).saturating_mul(MS_PER_DAY);
        let cutoff_ms = now_ms.saturating_sub(retention_ms);
        for batch_idx in 0..MAINTENANCE_MAX_BATCHES_PER_CYCLE {
            if state.is_shutting_down() {
                break;
            }
            let deleted = crate::features::observability::prune_expired_usage_logs_batch(
                &state.db,
                cutoff_ms,
                MAINTENANCE_BATCH_LIMIT,
            )
            .await?;
            total_logs = total_logs.saturating_add(deleted);
            if deleted < u64::from(MAINTENANCE_BATCH_LIMIT) {
                break;
            }
            if batch_idx + 1 < MAINTENANCE_MAX_BATCHES_PER_CYCLE && !state.is_shutting_down() {
                tokio::time::sleep(MAINTENANCE_INTER_BATCH_YIELD).await;
            }
        }
    }

    Ok((total_sessions, total_logs))
}

pub async fn serve_with_bounded_shutdown<F>(
    listener: tokio::net::TcpListener,
    app: Router,
    state: AppState,
    shutdown_signal: F,
    http_drain_timeout: Duration,
    settlement_drain_timeout: Duration,
) -> std::io::Result<()>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let (drain_started_tx, drain_started_rx) = tokio::sync::oneshot::channel::<()>();
    let serve_res = {
        let mut serve_fut = std::pin::pin!(
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                shutdown_signal.await;
                let _ = drain_started_tx.send(());
            })
            .into_future()
        );

        let state_for_drain = state.clone();
        tokio::select! {
            res = &mut serve_fut => Some(res),
            _ = async move {
                let _ = drain_started_rx.await;
                tokio::time::sleep(http_drain_timeout).await;
                tracing::warn!(
                    drain_timeout_ms = http_drain_timeout.as_millis(),
                    "HTTP graceful drain reached deadline; signaling active streams to close and settle"
                );
                state_for_drain.trigger_force_close_streams();
                tokio::time::sleep(Duration::from_millis(500)).await;
            } => None,
        }
    };

    state.initiate_shutdown();
    if !state.wait_for_settlements(settlement_drain_timeout).await {
        tracing::warn!(
            active_settlements = state.settlement_tracker.active_count(),
            "timed out waiting for background usage settlements during shutdown"
        );
    }

    match serve_res {
        Some(res) => res,
        None => Ok(()),
    }
}

pub fn spawn_maintenance_worker(state: AppState) -> tokio::task::JoinHandle<()> {
    let mut shutdown_rx = state.subscribe_shutdown();
    tokio::spawn(async move {
        if state.is_shutting_down() {
            return;
        }

        tokio::select! {
            _ = tokio::time::sleep(MAINTENANCE_INITIAL_DELAY) => {}
            _ = shutdown_rx.recv() => return,
        }

        loop {
            if state.is_shutting_down() {
                break;
            }
            match run_maintenance_cycle(&state, now_ms()).await {
                Ok((sessions_pruned, logs_pruned)) if sessions_pruned > 0 || logs_pruned > 0 => {
                    tracing::info!(
                        sessions_pruned,
                        logs_pruned,
                        "sqlite background maintenance pruned expired rows"
                    );
                }
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(
                        error = %err.message,
                        "sqlite background maintenance cycle reported an error"
                    );
                }
            }

            tokio::select! {
                _ = tokio::time::sleep(MAINTENANCE_INTERVAL) => {}
                _ = shutdown_rx.recv() => break,
            }
        }
    })
}
