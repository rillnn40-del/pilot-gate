//! Axum handlers for `/v1/models`, `/v1/chat/completions`, and narrow Playground contract.

use std::collections::VecDeque;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Instant;

use axum::Json;
use axum::body::Body;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{Extensions, HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use futures_util::{Stream, StreamExt, stream};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::task::JoinHandle;

use super::domain::{
    MAX_CHAT_REQUEST_BYTES, SseFrameDelta, SseUsageAccumulator, compute_tps, extract_bearer_token,
    extract_embeddings_usage, extract_non_stream_usage_and_deltas, extract_prompt_text_bytes,
    parse_chat_completions_request, parse_embeddings_request,
};
use super::mock_upstream::{BoxByteStream, UpstreamAttemptSuccess, UpstreamStreamError};
use super::settlement::{
    FailedProxyLogInput, SettlementInput, SettlementOutcome, record_failed_proxy_attempt,
    settle_completed_request,
};
use super::upstream::{
    SettlingByteStream, StreamSettlementContext, UpstreamEndpoint, dispatch_with_failover,
};
use crate::app::AppState;
use crate::features::auth::{self, UserStatus};
use crate::features::channels::{self, ModelPricingDto};
use crate::features::keys::{
    self, AuthenticatedVirtualKey, InFlightPermit, InFlightRejection, QuotaRejection,
    check_two_tier_quota, is_model_allowed,
};
use crate::shared::error::{
    ApiError, OpenAiError, extract_request_id, generate_request_id, now_ms,
};

const MAX_CANDIDATE_ATTEMPTS: usize = 3;

#[derive(Debug, Serialize)]
struct OpenAiModelItem {
    id: String,
    object: &'static str,
    created: i64,
    owned_by: &'static str,
}

#[derive(Debug, Serialize)]
struct OpenAiModelListResponse {
    object: &'static str,
    data: Vec<OpenAiModelItem>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlaygroundMessage {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PlaygroundRequestSpec {
    pub request_id: String,
    pub model: String,
    pub messages: Vec<PlaygroundMessage>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub stream: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PlaygroundStreamEvent {
    #[serde(rename_all = "camelCase")]
    Meta {
        request_id: String,
        server_now_ms: i64,
        model: String,
        key_mask: String,
    },
    #[serde(rename_all = "camelCase")]
    Delta {
        #[serde(skip_serializing_if = "Option::is_none")]
        content: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Done {
        ttft_ms: i64,
        duration_ms: i64,
        prompt_tokens: u64,
        cached_tokens: u64,
        completion_tokens: u64,
        is_estimated_usage: bool,
        cost_nano_usd: i64,
        tps: f64,
        balance_after_nano_usd: i64,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        status: u16,
        code: String,
        message: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        retry_after_sec: Option<u64>,
    },
}

pub(crate) type PlaygroundEventStream = Pin<Box<dyn Stream<Item = PlaygroundStreamEvent> + Send>>;

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

pub(super) async fn list_models_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Response {
    let raw_token = match extract_bearer_token(&headers) {
        Ok(tok) => tok,
        Err(err) => return err.into_response(),
    };

    let now = now_ms();
    let vkey = match keys::authenticate_bearer_key(&state.db.reader, raw_token, now).await {
        Ok(vk) => vk,
        Err(err) => return err.into_openai_error().into_response(),
    };

    match auth::get_user_balance_and_status(&state.db.reader, &vkey.user_id).await {
        Ok(Some((UserStatus::Active, _))) => {}
        Ok(Some((UserStatus::Disabled, _))) => {
            return OpenAiError::new(
                StatusCode::FORBIDDEN,
                "permission_error",
                "account_disabled",
                "User account is disabled",
            )
            .into_response();
        }
        Ok(None) => {
            return OpenAiError::invalid_api_key("User account not found").into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "failed to load user status for GET /v1/models");
            return OpenAiError::internal("Internal database error").into_response();
        }
    }

    let models =
        match channels::list_routable_models_for_allowlist(&state.db.reader, &vkey.allowed_models)
            .await
        {
            Ok(list) => list,
            Err(err) => {
                tracing::error!(error = %err, "failed listing routable models");
                return OpenAiError::internal("Internal database error").into_response();
            }
        };

    let data: Vec<OpenAiModelItem> = models
        .into_iter()
        .map(|m| OpenAiModelItem {
            id: m.model_id,
            object: "model",
            created: (m.updated_at_ms / 1_000).max(0),
            owned_by: "pilot-gate",
        })
        .collect();

    let mut resp = Json(OpenAiModelListResponse {
        object: "list",
        data,
    })
    .into_response();
    let hdrs = resp.headers_mut();
    hdrs.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    hdrs.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    resp
}

pub(super) async fn chat_completions_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let request_started = Instant::now();
    let request_id = extract_request_id(&extensions).unwrap_or_else(generate_request_id);

    // 1. Bearer sub-key SHA-256 authentication (strictly ignores cookies)
    let raw_token = match extract_bearer_token(&headers) {
        Ok(tok) => tok,
        Err(err) => return err.into_response(),
    };

    let now = now_ms();
    let vkey = match keys::authenticate_bearer_key(&state.db.reader, raw_token, now).await {
        Ok(vk) => vk,
        Err(err) => return err.into_openai_error().into_response(),
    };

    // 2. Account status + Two-tier quota preflight (zero write transaction)
    let balance_nano_usd =
        match auth::get_user_balance_and_status(&state.db.reader, &vkey.user_id).await {
            Ok(Some((UserStatus::Active, bal))) => bal,
            Ok(Some((UserStatus::Disabled, _))) => {
                return OpenAiError::new(
                    StatusCode::FORBIDDEN,
                    "permission_error",
                    "account_disabled",
                    "User account is disabled",
                )
                .into_response();
            }
            Ok(None) => {
                return OpenAiError::invalid_api_key("User account not found").into_response();
            }
            Err(err) => {
                tracing::error!(error = %err, "failed querying user balance for proxy preflight");
                return OpenAiError::internal("Internal database error").into_response();
            }
        };

    if let Err(quota_err) = check_two_tier_quota(
        balance_nano_usd,
        vkey.quota_limit_nano_usd,
        vkey.quota_used_nano_usd,
    ) {
        return quota_err.into_openai_error().into_response();
    }

    let inflight_permit = match state.inflight_limiter.try_acquire(
        &vkey.user_id,
        &vkey.id,
        balance_nano_usd,
        vkey.quota_limit_nano_usd,
        vkey.quota_used_nano_usd,
        state.config.max_user_inflight,
        state.config.inflight_reserve_nano_usd,
    ) {
        Ok(permit) => permit,
        Err(rej) => return rej.into_openai_error().into_response(),
    };

    // Parse & validate OpenAI request JSON (mapping > 8 MiB rejections to OpenAI JSON 413)
    let body = match body {
        Ok(b) => b,
        Err(rej) if rej.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return OpenAiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request_error",
                "request_too_large",
                format!(
                    "Request payload exceeds maximum size of {} bytes",
                    MAX_CHAT_REQUEST_BYTES
                ),
            )
            .into_response();
        }
        Err(_) => {
            return OpenAiError::bad_request("Failed to read request body").into_response();
        }
    };

    let parsed_req = match parse_chat_completions_request(&body) {
        Ok(req) => req,
        Err(err) => return err.into_response(),
    };

    // 3. Sub-key model allowlist + active model pricing check
    if !is_model_allowed(&vkey.allowed_models, &parsed_req.logical_model) {
        return OpenAiError::model_not_allowed(format!(
            "Model '{}' is not allowed for this virtual API key",
            parsed_req.logical_model
        ))
        .into_response();
    }

    let pricing: ModelPricingDto =
        match channels::get_model_pricing(&state.db.reader, &parsed_req.logical_model).await {
            Ok(Some(p)) if p.enabled => p,
            Ok(_) => {
                return OpenAiError::new(
                    StatusCode::NOT_FOUND,
                    "invalid_request_error",
                    "model_not_found",
                    format!(
                        "Model '{}' does not exist or is currently disabled",
                        parsed_req.logical_model
                    ),
                )
                .into_response();
            }
            Err(err) => {
                tracing::error!(error = %err, "failed querying model pricing");
                return OpenAiError::internal("Internal database error").into_response();
            }
        };

    // 4. GCRA per-key RPM rate limit check (429 rate_limit_exceeded + Retry-After)
    if let Err(rpm_err) = state.rate_limiter.check_openai(&vkey.id, vkey.rpm_limit) {
        return rpm_err.into_response();
    }

    // 5. Select up to 3 upstream candidates (zero write transaction)
    let candidates = match channels::select_candidates_for_model(
        &state.db.reader,
        &state.config.master_key,
        &state.router_state,
        &parsed_req.logical_model,
        now_ms(),
        MAX_CANDIDATE_ATTEMPTS,
    )
    .await
    {
        Ok(list) => list,
        Err(err) => {
            tracing::error!(error = %err.message, "candidate selection failed");
            return OpenAiError::internal("Failed to select upstream route").into_response();
        }
    };

    if candidates.is_empty() {
        return OpenAiError::upstream_error(format!(
            "No healthy upstream channels available for model '{}'",
            parsed_req.logical_model
        ))
        .into_response();
    }

    let last_candidate_meta = candidates
        .last()
        .map(|c| (c.channel_id.clone(), c.channel_name.clone()));

    // 6. Dispatch with pre-TTFT failover (up to 3 candidates)
    let dispatched = match dispatch_with_failover(
        &state,
        &candidates,
        &parsed_req.raw_body,
        UpstreamEndpoint::ChatCompletions {
            is_stream: parsed_req.is_stream,
        },
    )
    .await
    {
        Ok(ok) => ok,
        Err((openai_err, failover_attempts)) => {
            let (channel_id, channel_name) = match last_candidate_meta {
                Some((cid, cname)) => (Some(cid), Some(cname)),
                None => (None, None),
            };
            let status_i64 = i64::from(openai_err.status.as_u16());
            let err_code = if openai_err.status == StatusCode::BAD_GATEWAY {
                "UPSTREAM_ERROR".to_string()
            } else {
                openai_err.code.to_string()
            };
            let _ = record_failed_proxy_attempt(
                &state,
                FailedProxyLogInput {
                    request_id,
                    user_id: vkey.user_id,
                    virtual_key_id: vkey.id,
                    virtual_key_mask: vkey.key_mask,
                    channel_id,
                    channel_name,
                    logical_model: parsed_req.logical_model,
                    is_stream: parsed_req.is_stream,
                    status_code: status_i64,
                    error_code: err_code,
                    duration_ms: elapsed_ms(request_started),
                    failover_attempts,
                },
            )
            .await;
            return openai_err.into_response();
        }
    };

    match dispatched.success {
        UpstreamAttemptSuccess::NonStream { body, ttft_ms } => {
            let parsed_ns = extract_non_stream_usage_and_deltas(&body);
            let settle_res = settle_completed_request(
                &state,
                SettlementInput {
                    request_id,
                    user_id: vkey.user_id,
                    virtual_key_id: vkey.id,
                    virtual_key_mask: vkey.key_mask,
                    channel_id: dispatched.winner.channel_id,
                    channel_name: dispatched.winner.channel_name,
                    channel_key_id: dispatched.winner.channel_key_id,
                    logical_model: parsed_req.logical_model,
                    input_nano_per_1m: pricing.input_nano_per_1m,
                    cached_input_nano_per_1m: pricing.cached_input_nano_per_1m,
                    output_nano_per_1m: pricing.output_nano_per_1m,
                    is_stream: false,
                    prompt_bytes: parsed_req.prompt_bytes,
                    emitted_completion_bytes: parsed_ns.completion_bytes,
                    exact_usage: parsed_ns.exact_usage,
                    ttft_ms,
                    duration_ms: elapsed_ms(request_started),
                    failover_attempts: dispatched.failover_attempts,
                    error_code: None,
                },
            )
            .await;
            drop(inflight_permit);

            if let Err(err) = settle_res {
                tracing::error!(error = %err.message, "non-stream settlement failed");
                return OpenAiError::internal("Failed to settle request usage").into_response();
            }

            let mut resp = Response::new(Body::from(body));
            *resp.status_mut() = StatusCode::OK;
            let hdrs = resp.headers_mut();
            hdrs.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            hdrs.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            hdrs.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            resp
        }
        UpstreamAttemptSuccess::Stream {
            first_chunk,
            rest,
            ttft_ms,
        } => {
            let stream_ctx = StreamSettlementContext {
                request_id,
                user_id: vkey.user_id,
                virtual_key_id: vkey.id,
                virtual_key_mask: vkey.key_mask,
                channel_id: dispatched.winner.channel_id,
                channel_name: dispatched.winner.channel_name,
                channel_key_id: dispatched.winner.channel_key_id,
                logical_model: parsed_req.logical_model,
                input_nano_per_1m: pricing.input_nano_per_1m,
                cached_input_nano_per_1m: pricing.cached_input_nano_per_1m,
                output_nano_per_1m: pricing.output_nano_per_1m,
                prompt_bytes: parsed_req.prompt_bytes,
                ttft_ms,
                failover_attempts: dispatched.failover_attempts,
                request_started,
            };

            let settling_stream =
                SettlingByteStream::new(state, stream_ctx, inflight_permit, first_chunk, rest);

            let mut resp = Response::new(Body::from_stream(settling_stream));
            *resp.status_mut() = StatusCode::OK;
            let hdrs = resp.headers_mut();
            hdrs.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/event-stream; charset=utf-8"),
            );
            hdrs.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache, no-transform"),
            );
            hdrs.insert(
                header::HeaderName::from_static("x-accel-buffering"),
                HeaderValue::from_static("no"),
            );
            hdrs.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            resp
        }
    }
}

pub(super) async fn embeddings_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let request_started = Instant::now();
    let request_id = extract_request_id(&extensions).unwrap_or_else(generate_request_id);

    // 1. Bearer sub-key SHA-256 authentication (strictly ignores cookies)
    let raw_token = match extract_bearer_token(&headers) {
        Ok(tok) => tok,
        Err(err) => return err.into_response(),
    };

    let now = now_ms();
    let vkey = match keys::authenticate_bearer_key(&state.db.reader, raw_token, now).await {
        Ok(vk) => vk,
        Err(err) => return err.into_openai_error().into_response(),
    };

    // 2. Account status + Two-tier quota preflight + InFlight concurrency & soft-watermark guard
    let balance_nano_usd = match auth::get_user_balance_and_status(&state.db.reader, &vkey.user_id)
        .await
    {
        Ok(Some((UserStatus::Active, bal))) => bal,
        Ok(Some((UserStatus::Disabled, _))) => {
            return OpenAiError::new(
                StatusCode::FORBIDDEN,
                "permission_error",
                "account_disabled",
                "User account is disabled",
            )
            .into_response();
        }
        Ok(None) => {
            return OpenAiError::invalid_api_key("User account not found").into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "failed querying user balance for embeddings preflight");
            return OpenAiError::internal("Internal database error").into_response();
        }
    };

    if let Err(quota_err) = check_two_tier_quota(
        balance_nano_usd,
        vkey.quota_limit_nano_usd,
        vkey.quota_used_nano_usd,
    ) {
        return quota_err.into_openai_error().into_response();
    }

    let inflight_permit = match state.inflight_limiter.try_acquire(
        &vkey.user_id,
        &vkey.id,
        balance_nano_usd,
        vkey.quota_limit_nano_usd,
        vkey.quota_used_nano_usd,
        state.config.max_user_inflight,
        state.config.inflight_reserve_nano_usd,
    ) {
        Ok(permit) => permit,
        Err(rej) => return rej.into_openai_error().into_response(),
    };

    let body = match body {
        Ok(b) => b,
        Err(rej) if rej.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return OpenAiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request_error",
                "request_too_large",
                format!(
                    "Request payload exceeds maximum size of {} bytes",
                    MAX_CHAT_REQUEST_BYTES
                ),
            )
            .into_response();
        }
        Err(_) => {
            return OpenAiError::bad_request("Failed to read request body").into_response();
        }
    };

    let parsed_req = match parse_embeddings_request(&body) {
        Ok(req) => req,
        Err(err) => return err.into_response(),
    };

    // 3. Sub-key model allowlist + active model pricing check
    if !is_model_allowed(&vkey.allowed_models, &parsed_req.logical_model) {
        return OpenAiError::model_not_allowed(format!(
            "Model '{}' is not allowed for this virtual API key",
            parsed_req.logical_model
        ))
        .into_response();
    }

    let pricing: ModelPricingDto =
        match channels::get_model_pricing(&state.db.reader, &parsed_req.logical_model).await {
            Ok(Some(p)) if p.enabled => p,
            Ok(_) => {
                return OpenAiError::new(
                    StatusCode::NOT_FOUND,
                    "invalid_request_error",
                    "model_not_found",
                    format!(
                        "Model '{}' does not exist or is currently disabled",
                        parsed_req.logical_model
                    ),
                )
                .into_response();
            }
            Err(err) => {
                tracing::error!(error = %err, "failed querying embeddings model pricing");
                return OpenAiError::internal("Internal database error").into_response();
            }
        };

    // 4. GCRA per-key RPM rate limit check
    if let Err(rpm_err) = state.rate_limiter.check_openai(&vkey.id, vkey.rpm_limit) {
        return rpm_err.into_response();
    }

    // 5. Select up to 3 upstream candidates
    let candidates = match channels::select_candidates_for_model(
        &state.db.reader,
        &state.config.master_key,
        &state.router_state,
        &parsed_req.logical_model,
        now_ms(),
        MAX_CANDIDATE_ATTEMPTS,
    )
    .await
    {
        Ok(list) => list,
        Err(err) => {
            tracing::error!(error = %err.message, "embeddings candidate selection failed");
            return OpenAiError::internal("Failed to select upstream route").into_response();
        }
    };

    if candidates.is_empty() {
        return OpenAiError::upstream_error(format!(
            "No healthy upstream channels available for model '{}'",
            parsed_req.logical_model
        ))
        .into_response();
    }

    let last_candidate_meta = candidates
        .last()
        .map(|c| (c.channel_id.clone(), c.channel_name.clone()));

    let dispatched = match dispatch_with_failover(
        &state,
        &candidates,
        &parsed_req.raw_body,
        UpstreamEndpoint::Embeddings,
    )
    .await
    {
        Ok(ok) => ok,
        Err((openai_err, failover_attempts)) => {
            let (channel_id, channel_name) = match last_candidate_meta {
                Some((cid, cname)) => (Some(cid), Some(cname)),
                None => (None, None),
            };
            let status_i64 = i64::from(openai_err.status.as_u16());
            let err_code = if openai_err.status == StatusCode::BAD_GATEWAY {
                "UPSTREAM_ERROR".to_string()
            } else {
                openai_err.code.to_string()
            };
            let _ = record_failed_proxy_attempt(
                &state,
                FailedProxyLogInput {
                    request_id,
                    user_id: vkey.user_id,
                    virtual_key_id: vkey.id,
                    virtual_key_mask: vkey.key_mask,
                    channel_id,
                    channel_name,
                    logical_model: parsed_req.logical_model,
                    is_stream: false,
                    status_code: status_i64,
                    error_code: err_code,
                    duration_ms: elapsed_ms(request_started),
                    failover_attempts,
                },
            )
            .await;
            drop(inflight_permit);
            return openai_err.into_response();
        }
    };

    match dispatched.success {
        UpstreamAttemptSuccess::NonStream { body, ttft_ms } => {
            let exact_usage = extract_embeddings_usage(&body);
            let settle_res = settle_completed_request(
                &state,
                SettlementInput {
                    request_id,
                    user_id: vkey.user_id,
                    virtual_key_id: vkey.id,
                    virtual_key_mask: vkey.key_mask,
                    channel_id: dispatched.winner.channel_id,
                    channel_name: dispatched.winner.channel_name,
                    channel_key_id: dispatched.winner.channel_key_id,
                    logical_model: parsed_req.logical_model,
                    input_nano_per_1m: pricing.input_nano_per_1m,
                    cached_input_nano_per_1m: pricing.cached_input_nano_per_1m,
                    output_nano_per_1m: pricing.output_nano_per_1m,
                    is_stream: false,
                    prompt_bytes: parsed_req.prompt_bytes,
                    emitted_completion_bytes: 0,
                    exact_usage,
                    ttft_ms,
                    duration_ms: elapsed_ms(request_started),
                    failover_attempts: dispatched.failover_attempts,
                    error_code: None,
                },
            )
            .await;
            drop(inflight_permit);

            if let Err(err) = settle_res {
                tracing::error!(error = %err.message, "embeddings settlement failed");
                return OpenAiError::internal("Failed to settle request usage").into_response();
            }

            let mut resp = Response::new(Body::from(body));
            *resp.status_mut() = StatusCode::OK;
            let hdrs = resp.headers_mut();
            hdrs.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            hdrs.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            hdrs.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            resp
        }
        UpstreamAttemptSuccess::Stream { .. } => {
            drop(inflight_permit);
            OpenAiError::upstream_error("Unexpected streaming response from embeddings upstream")
                .into_response()
        }
    }
}

/// Drop-aware Playground event stream for Slice 6 (`POST /api/playground/completions`).
struct PlaygroundActiveStream {
    state: AppState,
    ctx: Option<StreamSettlementContext>,
    inflight_permit: Option<InFlightPermit>,
    ttft_ms: i64,
    pending_events: VecDeque<PlaygroundStreamEvent>,
    terminal_error: Option<PlaygroundStreamEvent>,
    upstream: Option<BoxByteStream>,
    accumulator: SseUsageAccumulator,
    settlement_handle: Option<JoinHandle<Result<(SettlementOutcome, i64), ApiError>>>,
    settled: bool,
}

impl PlaygroundActiveStream {
    fn new(
        state: AppState,
        ctx: StreamSettlementContext,
        inflight_permit: InFlightPermit,
        meta_event: PlaygroundStreamEvent,
        first_chunk: Bytes,
        rest: BoxByteStream,
    ) -> Self {
        let mut accumulator = SseUsageAccumulator::new();
        let mut pending_events = VecDeque::new();
        pending_events.push_back(meta_event);

        if !first_chunk.is_empty() {
            for delta in accumulator.feed_bytes(&first_chunk) {
                pending_events.push_back(delta_to_playground_event(delta));
            }
        }

        let ttft_ms = ctx.ttft_ms;
        Self {
            state,
            ctx: Some(ctx),
            inflight_permit: Some(inflight_permit),
            ttft_ms,
            pending_events,
            terminal_error: None,
            upstream: Some(rest),
            accumulator,
            settlement_handle: None,
            settled: false,
        }
    }

    fn spawn_settlement_once(
        &mut self,
        error_code: Option<String>,
    ) -> Option<JoinHandle<Result<(SettlementOutcome, i64), ApiError>>> {
        if self.settled {
            return None;
        }
        self.settled = true;
        self.upstream = None;
        for delta in self.accumulator.finish() {
            self.pending_events
                .push_back(delta_to_playground_event(delta));
        }
        let permit = self.inflight_permit.take();

        let ctx = self.ctx.take()?;
        let duration_ms = elapsed_ms(ctx.request_started);
        let input = SettlementInput {
            request_id: ctx.request_id,
            user_id: ctx.user_id,
            virtual_key_id: ctx.virtual_key_id,
            virtual_key_mask: ctx.virtual_key_mask,
            channel_id: ctx.channel_id,
            channel_name: ctx.channel_name,
            channel_key_id: ctx.channel_key_id,
            logical_model: ctx.logical_model,
            input_nano_per_1m: ctx.input_nano_per_1m,
            cached_input_nano_per_1m: ctx.cached_input_nano_per_1m,
            output_nano_per_1m: ctx.output_nano_per_1m,
            is_stream: true,
            prompt_bytes: ctx.prompt_bytes,
            emitted_completion_bytes: self.accumulator.emitted_completion_bytes(),
            exact_usage: self.accumulator.exact_usage(),
            ttft_ms: ctx.ttft_ms,
            duration_ms,
            failover_attempts: ctx.failover_attempts,
            error_code,
        };

        let state = self.state.clone();
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            drop(permit);
            return None;
        };
        Some(rt.spawn(async move {
            let res = settle_completed_request(&state, input).await;
            drop(permit);
            let outcome = res?;
            Ok((outcome, duration_ms))
        }))
    }
}

fn delta_to_playground_event(delta: SseFrameDelta) -> PlaygroundStreamEvent {
    PlaygroundStreamEvent::Delta {
        content: delta.content,
        reasoning: delta.reasoning,
    }
}

impl Stream for PlaygroundActiveStream {
    type Item = PlaygroundStreamEvent;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        loop {
            if let Some(ev) = this.pending_events.pop_front() {
                return Poll::Ready(Some(ev));
            }

            if let Some(handle) = this.settlement_handle.as_mut() {
                return match Pin::new(handle).poll(cx) {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(join_res) => {
                        this.settlement_handle = None;
                        if let Some(err_ev) = this.terminal_error.take() {
                            return Poll::Ready(Some(err_ev));
                        }
                        let ev = match join_res {
                            Ok(Ok((outcome, duration_ms))) => PlaygroundStreamEvent::Done {
                                ttft_ms: this.ttft_ms.max(0),
                                duration_ms: duration_ms.max(this.ttft_ms.max(0)),
                                prompt_tokens: outcome.prompt_tokens,
                                cached_tokens: outcome.cached_tokens,
                                completion_tokens: outcome.completion_tokens,
                                is_estimated_usage: outcome.is_estimated_usage,
                                cost_nano_usd: outcome.cost_nano_usd,
                                tps: compute_tps(outcome.completion_tokens, duration_ms),
                                balance_after_nano_usd: outcome.balance_after_nano_usd,
                            },
                            _ => PlaygroundStreamEvent::Error {
                                status: 500,
                                code: "INTERNAL_ERROR".to_string(),
                                message: "Failed to persist Playground usage settlement"
                                    .to_string(),
                                retry_after_sec: None,
                            },
                        };
                        Poll::Ready(Some(ev))
                    }
                };
            }

            if let Some(err_ev) = this.terminal_error.take() {
                return Poll::Ready(Some(err_ev));
            }

            if this.settled {
                return Poll::Ready(None);
            }

            let Some(upstream) = this.upstream.as_mut() else {
                this.settlement_handle = this.spawn_settlement_once(None);
                continue;
            };

            match upstream.as_mut().poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    for delta in this.accumulator.feed_bytes(&chunk) {
                        this.pending_events
                            .push_back(delta_to_playground_event(delta));
                    }
                }
                Poll::Ready(Some(Err(err))) => {
                    let code = match err {
                        UpstreamStreamError::TimedOut => "UPSTREAM_STREAM_TIMEOUT",
                        UpstreamStreamError::Interrupted(_) => "UPSTREAM_STREAM_INTERRUPTED",
                    };
                    this.terminal_error = Some(PlaygroundStreamEvent::Error {
                        status: 502,
                        code: code.to_string(),
                        message: "Upstream stream interrupted after first byte".to_string(),
                        retry_after_sec: None,
                    });
                    this.settlement_handle = this.spawn_settlement_once(Some(code.to_string()));
                }
                Poll::Ready(None) => {
                    this.settlement_handle = this.spawn_settlement_once(None);
                }
            }
        }
    }
}

impl Drop for PlaygroundActiveStream {
    fn drop(&mut self) {
        self.upstream = None;
        if !self.settled {
            let _ = self.spawn_settlement_once(Some("CLIENT_DISCONNECTED".to_string()));
        }
    }
}

fn single_meta_and_error_stream(
    meta: PlaygroundStreamEvent,
    status: u16,
    code: impl Into<String>,
    message: impl Into<String>,
    retry_after_sec: Option<u64>,
) -> PlaygroundEventStream {
    Box::pin(stream::iter([
        meta,
        PlaygroundStreamEvent::Error {
            status,
            code: code.into(),
            message: message.into(),
            retry_after_sec,
        },
    ]))
}

/// Narrow `pub(crate)` orchestration entry point reserved for Slice 6 (`POST /api/playground/completions`).
///
/// Reuses the exact same two-tier quota preflight, model allowlist/pricing validation, GCRA RPM
/// rate limiter, 3-attempt pre-TTFT failover, `Drop` cancellation guard, and `< 5ms` `BEGIN IMMEDIATE`
/// settlement pipeline as `/v1/chat/completions`.
pub(crate) fn execute_playground_completion(
    state: AppState,
    vkey: AuthenticatedVirtualKey,
    spec: PlaygroundRequestSpec,
) -> PlaygroundEventStream {
    let future_stream = async move {
        let request_started = Instant::now();
        let request_id = if spec.request_id.trim().is_empty() {
            generate_request_id()
        } else {
            spec.request_id.trim().to_string()
        };
        let logical_model = spec.model.trim().to_string();
        let meta = PlaygroundStreamEvent::Meta {
            request_id: request_id.clone(),
            server_now_ms: now_ms(),
            model: logical_model.clone(),
            key_mask: vkey.key_mask.clone(),
        };

        if logical_model.is_empty() || spec.messages.is_empty() {
            return single_meta_and_error_stream(
                meta,
                400,
                "VALIDATION_FAILED",
                "model and non-empty messages are required",
                None,
            );
        }

        // 1. User status & two-tier quota preflight
        let balance_nano_usd =
            match auth::get_user_balance_and_status(&state.db.reader, &vkey.user_id).await {
                Ok(Some((UserStatus::Active, bal))) => bal,
                Ok(Some((UserStatus::Disabled, _))) => {
                    return single_meta_and_error_stream(
                        meta,
                        401,
                        "SESSION_EXPIRED",
                        "User account is disabled",
                        None,
                    );
                }
                Ok(None) => {
                    return single_meta_and_error_stream(
                        meta,
                        401,
                        "SESSION_EXPIRED",
                        "User account not found",
                        None,
                    );
                }
                Err(_) => {
                    return single_meta_and_error_stream(
                        meta,
                        500,
                        "INTERNAL_ERROR",
                        "Failed to load account balance",
                        None,
                    );
                }
            };

        if let Err(quota_err) = check_two_tier_quota(
            balance_nano_usd,
            vkey.quota_limit_nano_usd,
            vkey.quota_used_nano_usd,
        ) {
            let msg = match quota_err {
                QuotaRejection::WalletBalanceExhausted => "Insufficient wallet balance",
                QuotaRejection::VirtualKeyQuotaExceeded => "Virtual key quota limit exceeded",
            };
            return single_meta_and_error_stream(meta, 429, "INSUFFICIENT_QUOTA", msg, None);
        }

        let inflight_permit = match state.inflight_limiter.try_acquire(
            &vkey.user_id,
            &vkey.id,
            balance_nano_usd,
            vkey.quota_limit_nano_usd,
            vkey.quota_used_nano_usd,
            state.config.max_user_inflight,
            state.config.inflight_reserve_nano_usd,
        ) {
            Ok(permit) => permit,
            Err(InFlightRejection::TooManyConcurrentRequests) => {
                return single_meta_and_error_stream(
                    meta,
                    429,
                    "RATE_LIMITED",
                    "Too many concurrent in-flight requests for this account",
                    Some(1),
                );
            }
            Err(InFlightRejection::InsufficientWalletBalance) => {
                return single_meta_and_error_stream(
                    meta,
                    429,
                    "INSUFFICIENT_QUOTA",
                    "Insufficient wallet balance to cover concurrent in-flight requests",
                    None,
                );
            }
            Err(InFlightRejection::InsufficientVirtualKeyQuota) => {
                return single_meta_and_error_stream(
                    meta,
                    429,
                    "INSUFFICIENT_QUOTA",
                    "Virtual key quota insufficient to cover concurrent in-flight requests",
                    None,
                );
            }
        };

        // 2. Allowlist & model pricing check
        if !is_model_allowed(&vkey.allowed_models, &logical_model) {
            return single_meta_and_error_stream(
                meta,
                403,
                "MODEL_NOT_ALLOWED",
                format!("Model '{logical_model}' is not allowed for this virtual key"),
                None,
            );
        }

        let pricing = match channels::get_model_pricing(&state.db.reader, &logical_model).await {
            Ok(Some(p)) if p.enabled => p,
            Ok(_) => {
                return single_meta_and_error_stream(
                    meta,
                    404,
                    "NOT_FOUND",
                    format!("Model '{logical_model}' does not exist or is disabled"),
                    None,
                );
            }
            Err(_) => {
                return single_meta_and_error_stream(
                    meta,
                    500,
                    "INTERNAL_ERROR",
                    "Failed to load model pricing",
                    None,
                );
            }
        };

        // 3. GCRA RPM check
        if let Err(api_err) = state.rate_limiter.check_api(&vkey.id, vkey.rpm_limit) {
            return single_meta_and_error_stream(
                meta,
                api_err.status.as_u16(),
                api_err.code.into_owned(),
                api_err.message,
                api_err.retry_after_secs,
            );
        }

        // 4. Select candidates
        let candidates = match channels::select_candidates_for_model(
            &state.db.reader,
            &state.config.master_key,
            &state.router_state,
            &logical_model,
            now_ms(),
            MAX_CANDIDATE_ATTEMPTS,
        )
        .await
        {
            Ok(list) if !list.is_empty() => list,
            Ok(_) => {
                return single_meta_and_error_stream(
                    meta,
                    502,
                    "UPSTREAM_ERROR",
                    format!("No healthy upstream channels available for model '{logical_model}'"),
                    None,
                );
            }
            Err(err) => {
                return single_meta_and_error_stream(
                    meta,
                    500,
                    "INTERNAL_ERROR",
                    err.message,
                    None,
                );
            }
        };

        // Build OpenAI payload Map
        let messages_json: Vec<Value> = spec
            .messages
            .iter()
            .map(|m| json!({ "role": m.role, "content": m.content }))
            .collect();
        let prompt_bytes = extract_prompt_text_bytes(&messages_json);

        let mut raw_body = Map::new();
        raw_body.insert("model".to_string(), Value::String(logical_model.clone()));
        raw_body.insert("messages".to_string(), Value::Array(messages_json));
        raw_body.insert("stream".to_string(), Value::Bool(spec.stream));
        if let Some(max_toks) = spec.max_tokens {
            raw_body.insert("max_tokens".to_string(), json!(max_toks));
        }
        if let Some(temp) = spec.temperature {
            raw_body.insert("temperature".to_string(), json!(temp));
        }

        let last_candidate_meta = candidates
            .last()
            .map(|c| (c.channel_id.clone(), c.channel_name.clone()));

        let dispatched = match dispatch_with_failover(
            &state,
            &candidates,
            &raw_body,
            UpstreamEndpoint::ChatCompletions {
                is_stream: spec.stream,
            },
        )
        .await
        {
            Ok(ok) => ok,
            Err((openai_err, failover_attempts)) => {
                let (channel_id, channel_name) = match last_candidate_meta {
                    Some((cid, cname)) => (Some(cid), Some(cname)),
                    None => (None, None),
                };
                let status_u16 = openai_err.status.as_u16();
                let code = if openai_err.status == StatusCode::BAD_GATEWAY {
                    "UPSTREAM_ERROR".to_string()
                } else {
                    "VALIDATION_FAILED".to_string()
                };
                let _ = record_failed_proxy_attempt(
                    &state,
                    FailedProxyLogInput {
                        request_id,
                        user_id: vkey.user_id,
                        virtual_key_id: vkey.id,
                        virtual_key_mask: vkey.key_mask,
                        channel_id,
                        channel_name,
                        logical_model,
                        is_stream: spec.stream,
                        status_code: i64::from(status_u16),
                        error_code: code.clone(),
                        duration_ms: elapsed_ms(request_started),
                        failover_attempts,
                    },
                )
                .await;
                return single_meta_and_error_stream(
                    meta,
                    status_u16,
                    code,
                    openai_err.message,
                    openai_err.retry_after_secs,
                );
            }
        };

        match dispatched.success {
            UpstreamAttemptSuccess::NonStream { body, ttft_ms } => {
                let parsed_ns = extract_non_stream_usage_and_deltas(&body);
                let duration_ms = elapsed_ms(request_started);
                let settle_res = settle_completed_request(
                    &state,
                    SettlementInput {
                        request_id,
                        user_id: vkey.user_id,
                        virtual_key_id: vkey.id,
                        virtual_key_mask: vkey.key_mask,
                        channel_id: dispatched.winner.channel_id,
                        channel_name: dispatched.winner.channel_name,
                        channel_key_id: dispatched.winner.channel_key_id,
                        logical_model,
                        input_nano_per_1m: pricing.input_nano_per_1m,
                        cached_input_nano_per_1m: pricing.cached_input_nano_per_1m,
                        output_nano_per_1m: pricing.output_nano_per_1m,
                        is_stream: false,
                        prompt_bytes,
                        emitted_completion_bytes: parsed_ns.completion_bytes,
                        exact_usage: parsed_ns.exact_usage,
                        ttft_ms,
                        duration_ms,
                        failover_attempts: dispatched.failover_attempts,
                        error_code: None,
                    },
                )
                .await;
                drop(inflight_permit);

                match settle_res {
                    Ok(outcome) => {
                        let mut out = Vec::with_capacity(3);
                        out.push(meta);
                        if parsed_ns.content.is_some() || parsed_ns.reasoning.is_some() {
                            out.push(PlaygroundStreamEvent::Delta {
                                content: parsed_ns.content,
                                reasoning: parsed_ns.reasoning,
                            });
                        }
                        out.push(PlaygroundStreamEvent::Done {
                            ttft_ms: ttft_ms.max(0),
                            duration_ms: duration_ms.max(0),
                            prompt_tokens: outcome.prompt_tokens,
                            cached_tokens: outcome.cached_tokens,
                            completion_tokens: outcome.completion_tokens,
                            is_estimated_usage: outcome.is_estimated_usage,
                            cost_nano_usd: outcome.cost_nano_usd,
                            tps: compute_tps(outcome.completion_tokens, duration_ms),
                            balance_after_nano_usd: outcome.balance_after_nano_usd,
                        });
                        Box::pin(stream::iter(out))
                    }
                    Err(err) => {
                        single_meta_and_error_stream(meta, 500, "INTERNAL_ERROR", err.message, None)
                    }
                }
            }
            UpstreamAttemptSuccess::Stream {
                first_chunk,
                rest,
                ttft_ms,
            } => {
                let ctx = StreamSettlementContext {
                    request_id,
                    user_id: vkey.user_id,
                    virtual_key_id: vkey.id,
                    virtual_key_mask: vkey.key_mask,
                    channel_id: dispatched.winner.channel_id,
                    channel_name: dispatched.winner.channel_name,
                    channel_key_id: dispatched.winner.channel_key_id,
                    logical_model,
                    input_nano_per_1m: pricing.input_nano_per_1m,
                    cached_input_nano_per_1m: pricing.cached_input_nano_per_1m,
                    output_nano_per_1m: pricing.output_nano_per_1m,
                    prompt_bytes,
                    ttft_ms,
                    failover_attempts: dispatched.failover_attempts,
                    request_started,
                };
                let pg_stream: PlaygroundEventStream = Box::pin(PlaygroundActiveStream::new(
                    state,
                    ctx,
                    inflight_permit,
                    meta,
                    first_chunk,
                    rest,
                ));
                pg_stream
            }
        }
    };

    Box::pin(stream::once(future_stream).flatten())
}
