//! Axum control-plane HTTP & SSE handlers for Slice 6 (`observability`):
//! - `GET /logs` (composite keyset cursor pagination, strict tenant isolation)
//! - `POST /playground/completions` (CSRF-guarded 4-frame controlled SSE stream)
//! - `GET /admin/live/sse` (admin-only 1Hz live traffic SSE with 15s `: ping` & shutdown `done`)

use std::convert::Infallible;
use std::time::Duration;

use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{Extensions, HeaderName, HeaderValue, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use tokio::sync::broadcast;
use tokio::time::{Instant, Interval, MissedTickBehavior};

use super::domain::{
    LIVE_WINDOW_SECONDS, ListLogsResponse, LiveMetaEvent, LiveShutdownDonePayload,
    LiveWindowAggregator, PlaygroundCompletionRequest, PlaygroundCredentialSelector,
    clamp_logs_limit, encode_playground_sse_frame, parse_log_cursor, parse_status_filter,
    validate_playground_request,
};
use super::repo::{self, LogsQuerySpec};
use crate::app::AppState;
use crate::features::auth::{AdminUser, AuthUser, UserRole};
use crate::features::keys;
use crate::features::proxy::{self, PlaygroundRequestSpec};
use crate::shared::error::{ApiError, ApiJson, extract_request_id, generate_request_id, now_ms};

const SSE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(15);
const LIVE_TICK_INTERVAL: Duration = Duration::from_secs(1);

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/logs", get(list_logs_handler))
        .route(
            "/playground/completions",
            post(playground_completions_handler),
        )
        .route("/admin/live/sse", get(admin_live_sse_handler))
}

fn attach_req_id(mut err: ApiError, req_id: Option<String>) -> ApiError {
    if let Some(id) = req_id {
        err = err.with_request_id(id);
    }
    err
}

fn apply_sse_headers(mut resp: Response) -> Response {
    let headers = resp.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-cache, no-transform"),
    );
    headers.insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogsQueryParams {
    limit: Option<i64>,
    cursor: Option<String>,
    q: Option<String>,
    status: Option<String>,
    model: Option<String>,
    scope: Option<String>,
}

async fn list_logs_handler(
    State(state): State<AppState>,
    user: AuthUser,
    extensions: Extensions,
    query_res: Result<Query<LogsQueryParams>, QueryRejection>,
) -> Result<Json<ListLogsResponse>, ApiError> {
    let req_id = extract_request_id(&extensions);
    let Query(params) = query_res.map_err(|rej| {
        attach_req_id(
            ApiError::validation_failed(format!("invalid query parameters: {}", rej.body_text())),
            req_id.clone(),
        )
    })?;

    // Strict tenant isolation: non-admins are unconditionally pinned to `user.user_id`
    // regardless of what `scope` query parameter they pass.
    let is_admin_global = user.role == UserRole::Admin
        && params
            .scope
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| s == "all");
    let user_id_filter = if is_admin_global {
        None
    } else {
        Some(user.user_id)
    };

    let status = parse_status_filter(params.status.as_deref())
        .map_err(|err| attach_req_id(err, req_id.clone()))?;

    let cursor = match params.cursor.as_deref() {
        Some(raw) => Some(parse_log_cursor(raw).map_err(|err| attach_req_id(err, req_id.clone()))?),
        None => None,
    };

    let model = params
        .model
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let search_q = params
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let spec = LogsQuerySpec {
        user_id_filter,
        status,
        model,
        search_q,
        cursor,
        limit: clamp_logs_limit(params.limit),
    };

    let (items, next_cursor) = repo::query_usage_logs_page(&state.db.reader, &spec)
        .await
        .map_err(|err| attach_req_id(err, req_id))?;

    Ok(Json(ListLogsResponse {
        server_now_ms: now_ms(),
        items,
        next_cursor,
    }))
}

async fn playground_completions_handler(
    State(state): State<AppState>,
    user: AuthUser,
    extensions: Extensions,
    ApiJson(payload): ApiJson<PlaygroundCompletionRequest>,
) -> Result<Response, ApiError> {
    let req_id = extract_request_id(&extensions);
    let validated =
        validate_playground_request(payload).map_err(|err| attach_req_id(err, req_id.clone()))?;

    let now = now_ms();
    let vkey = match &validated.credential {
        PlaygroundCredentialSelector::VirtualKeyId(key_id) => {
            keys::authenticate_owned_key_by_id(&state.db.reader, &user.user_id, key_id, now)
                .await
                .map_err(|err| attach_req_id(err.into_api_error(), req_id.clone()))?
        }
        PlaygroundCredentialSelector::RawApiKey(raw_key) => {
            keys::authenticate_owned_bearer_key(&state.db.reader, &user.user_id, raw_key, now)
                .await
                .map_err(|err| attach_req_id(err.into_api_error(), req_id.clone()))?
        }
    };

    let request_id = req_id.unwrap_or_else(generate_request_id);
    let spec = PlaygroundRequestSpec {
        request_id,
        model: validated.model,
        messages: validated.messages,
        max_tokens: validated.max_tokens,
        temperature: validated.temperature,
        stream: validated.stream,
    };

    let pg_stream = proxy::execute_playground_completion(state, vkey, spec);
    let sse_stream = pg_stream.map(|item| {
        let (event_name, json_data) = encode_playground_sse_frame(item);
        Ok::<Event, Infallible>(Event::default().event(event_name).data(json_data))
    });

    let sse = Sse::new(sse_stream).keep_alive(
        KeepAlive::new()
            .interval(SSE_HEARTBEAT_INTERVAL)
            .text("ping"),
    );

    Ok(apply_sse_headers(sse.into_response()))
}

enum LiveSsePhase {
    EmitMeta(LiveMetaEvent),
    EmitShutdownDone,
    Running,
    Finished,
}

struct LiveSseStreamContext {
    phase: LiveSsePhase,
    state: AppState,
    aggregator: LiveWindowAggregator,
    live_rx: broadcast::Receiver<super::domain::RecordedLiveRequest>,
    shutdown_rx: broadcast::Receiver<()>,
    tick_interval: Interval,
}

fn shutdown_done_sse_event() -> Event {
    let payload = LiveShutdownDonePayload {
        reason: "server_shutdown",
    };
    let data = serde_json::to_string(&payload)
        .unwrap_or_else(|_| r#"{"reason":"server_shutdown"}"#.to_string());
    Event::default().event("done").data(data)
}

async fn admin_live_sse_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
) -> Result<Response, ApiError> {
    let req_id = extract_request_id(&extensions);

    // Subscribe to shutdown and live request channels BEFORE taking the initial DB/memory snapshot
    // so zero events or shutdown notifications can slip through the gap.
    let shutdown_rx = state.subscribe_shutdown();
    let live_rx = state.live_hub.subscribe();

    let now = now_ms();
    let since_ms = now.saturating_sub(LIVE_WINDOW_SECONDS * 1_000);
    let mut snapshot_items = repo::load_recent_live_requests(&state.db.reader, since_ms)
        .await
        .map_err(|err| attach_req_id(ApiError::from(err), req_id))?;
    snapshot_items.extend(state.live_hub.snapshot_recent());

    let (aggregator, meta_event) = LiveWindowAggregator::from_snapshot(now, snapshot_items);

    let mut tick_interval =
        tokio::time::interval_at(Instant::now() + LIVE_TICK_INTERVAL, LIVE_TICK_INTERVAL);
    tick_interval.set_missed_tick_behavior(MissedTickBehavior::Skip);

    let initial_ctx = LiveSseStreamContext {
        phase: LiveSsePhase::EmitMeta(meta_event),
        state,
        aggregator,
        live_rx,
        shutdown_rx,
        tick_interval,
    };

    let sse_stream = stream::unfold(initial_ctx, |mut ctx| async move {
        loop {
            match std::mem::replace(&mut ctx.phase, LiveSsePhase::Finished) {
                LiveSsePhase::EmitMeta(meta) => {
                    let data = serde_json::to_string(&meta).unwrap_or_else(|_| "{}".to_string());
                    ctx.phase = if ctx.state.is_shutting_down() {
                        LiveSsePhase::EmitShutdownDone
                    } else {
                        LiveSsePhase::Running
                    };
                    let event = Event::default().event("meta").data(data);
                    return Some((Ok::<Event, Infallible>(event), ctx));
                }
                LiveSsePhase::EmitShutdownDone => {
                    ctx.phase = LiveSsePhase::Finished;
                    return Some((Ok::<Event, Infallible>(shutdown_done_sse_event()), ctx));
                }
                LiveSsePhase::Finished => {
                    return None;
                }
                LiveSsePhase::Running => {
                    if ctx.state.is_shutting_down() {
                        ctx.phase = LiveSsePhase::Finished;
                        return Some((Ok::<Event, Infallible>(shutdown_done_sse_event()), ctx));
                    }

                    tokio::select! {
                        biased;

                        _ = ctx.shutdown_rx.recv() => {
                            ctx.phase = LiveSsePhase::Finished;
                            return Some((Ok::<Event, Infallible>(shutdown_done_sse_event()), ctx));
                        }

                        recv_res = ctx.live_rx.recv() => {
                            match recv_res {
                                Ok(recorded) => {
                                    if let Some(tick) = ctx.aggregator.record_live_request(now_ms(), recorded) {
                                        let data = serde_json::to_string(&tick).unwrap_or_else(|_| "{}".to_string());
                                        ctx.phase = LiveSsePhase::Running;
                                        return Some((
                                            Ok::<Event, Infallible>(Event::default().event("tick").data(data)),
                                            ctx,
                                        ));
                                    }
                                    ctx.phase = LiveSsePhase::Running;
                                }
                                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                    tracing::debug!(skipped, "admin live SSE subscriber lagged behind ring");
                                    ctx.phase = LiveSsePhase::Running;
                                }
                                Err(broadcast::error::RecvError::Closed) => {
                                    ctx.phase = LiveSsePhase::Finished;
                                    return Some((Ok::<Event, Infallible>(shutdown_done_sse_event()), ctx));
                                }
                            }
                        }

                        _ = ctx.tick_interval.tick() => {
                            if ctx.state.is_shutting_down() {
                                ctx.phase = LiveSsePhase::Finished;
                                return Some((Ok::<Event, Infallible>(shutdown_done_sse_event()), ctx));
                            }
                            let tick = ctx.aggregator.tick_second(now_ms());
                            let data = serde_json::to_string(&tick).unwrap_or_else(|_| "{}".to_string());
                            ctx.phase = LiveSsePhase::Running;
                            return Some((
                                Ok::<Event, Infallible>(Event::default().event("tick").data(data)),
                                ctx,
                            ));
                        }
                    }
                }
            }
        }
    });

    let sse = Sse::new(sse_stream).keep_alive(
        KeepAlive::new()
            .interval(SSE_HEARTBEAT_INTERVAL)
            .text("ping"),
    );

    Ok(apply_sse_headers(sse.into_response()))
}
