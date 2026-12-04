//! Axum handlers for `/v1/models`, `/v1/chat/completions`, and narrow Playground contract.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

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
    MAX_CHAT_REQUEST_BYTES, MAX_NON_STREAM_RESPONSE_BYTES, ParsedNonStreamCompletion,
    SseFrameDelta, SseProtocol, SseUsageAccumulator, build_anthropic_upstream_payload, compute_tps,
    extract_anthropic_forward_headers, extract_anthropic_non_stream_usage_and_deltas,
    extract_bearer_token, extract_embeddings_usage, extract_non_stream_usage_and_deltas,
    extract_prompt_text_bytes, extract_responses_non_stream_usage_and_deltas,
    measure_json_map_text_bytes, parse_anthropic_count_tokens_request,
    parse_anthropic_messages_request, parse_chat_completions_request, parse_embeddings_request,
    parse_responses_request, redact_upstream_error_with_secret,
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
use crate::features::channels::{self, ChannelProtocol, ModelPricingDto, UpstreamCandidate};
use crate::features::keys::{
    self, AuthenticatedVirtualKey, InFlightPermit, InFlightRejection, check_two_tier_quota,
    is_model_allowed,
};
use crate::shared::error::{
    AnthropicError, ApiError, OpenAiError, extract_request_id, generate_request_id, now_ms,
};
use crate::shared::money::{ceil_token_cost_nano_usd, estimate_tokens_from_bytes};
use crate::shared::ssrf;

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

#[derive(Debug)]
enum ProxyAdmissionError {
    InvalidApiKey(String),
    AccountDisabled,
    AccountNotFound,
    PayloadTooLarge,
    BadRequest(String),
    ModelNotAllowed(String),
    ModelNotFound(String),
    InsufficientQuota(String),
    RateLimited {
        message: String,
        retry_after_secs: u64,
    },
    NoHealthyChannels(String),
    Internal(String),
}

impl ProxyAdmissionError {
    fn into_openai_error(self) -> OpenAiError {
        match self {
            Self::InvalidApiKey(msg) => OpenAiError::invalid_api_key(msg),
            Self::AccountDisabled => OpenAiError::new(
                StatusCode::FORBIDDEN,
                "permission_error",
                "account_disabled",
                "User account is disabled",
            ),
            Self::AccountNotFound => OpenAiError::invalid_api_key("User account not found"),
            Self::PayloadTooLarge => OpenAiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "invalid_request_error",
                "request_too_large",
                format!(
                    "Request payload exceeds maximum size of {} bytes",
                    MAX_CHAT_REQUEST_BYTES
                ),
            ),
            Self::BadRequest(msg) => OpenAiError::bad_request(msg),
            Self::ModelNotAllowed(model) => OpenAiError::model_not_allowed(format!(
                "Model '{model}' is not allowed for this virtual API key"
            )),
            Self::ModelNotFound(model) => OpenAiError::new(
                StatusCode::NOT_FOUND,
                "invalid_request_error",
                "model_not_found",
                format!("Model '{model}' does not exist or is currently disabled"),
            ),
            Self::InsufficientQuota(msg) => OpenAiError::insufficient_quota(msg),
            Self::RateLimited {
                message,
                retry_after_secs,
            } => OpenAiError::rate_limited(message, retry_after_secs),
            Self::NoHealthyChannels(model) => OpenAiError::upstream_error(format!(
                "No healthy upstream channels available for model '{model}'"
            )),
            Self::Internal(msg) => OpenAiError::internal(msg),
        }
    }

    fn into_anthropic_error(self) -> AnthropicError {
        AnthropicError::from_openai_error(self.into_openai_error())
    }

    fn into_playground_stream(self, meta: PlaygroundStreamEvent) -> PlaygroundEventStream {
        match self {
            Self::InvalidApiKey(msg) => {
                single_meta_and_error_stream(meta, 401, "INVALID_API_KEY", msg, None)
            }
            Self::AccountDisabled => single_meta_and_error_stream(
                meta,
                401,
                "SESSION_EXPIRED",
                "User account is disabled",
                None,
            ),
            Self::AccountNotFound => single_meta_and_error_stream(
                meta,
                401,
                "SESSION_EXPIRED",
                "User account not found",
                None,
            ),
            Self::PayloadTooLarge => single_meta_and_error_stream(
                meta,
                413,
                "VALIDATION_FAILED",
                format!(
                    "Request payload exceeds maximum size of {} bytes",
                    MAX_CHAT_REQUEST_BYTES
                ),
                None,
            ),
            Self::BadRequest(msg) => {
                single_meta_and_error_stream(meta, 400, "VALIDATION_FAILED", msg, None)
            }
            Self::ModelNotAllowed(model) => single_meta_and_error_stream(
                meta,
                403,
                "MODEL_NOT_ALLOWED",
                format!("Model '{model}' is not allowed for this virtual key"),
                None,
            ),
            Self::ModelNotFound(model) => single_meta_and_error_stream(
                meta,
                404,
                "NOT_FOUND",
                format!("Model '{model}' does not exist or is disabled"),
                None,
            ),
            Self::InsufficientQuota(msg) => {
                single_meta_and_error_stream(meta, 429, "INSUFFICIENT_QUOTA", msg, None)
            }
            Self::RateLimited {
                message,
                retry_after_secs,
            } => single_meta_and_error_stream(
                meta,
                429,
                "RATE_LIMITED",
                message,
                Some(retry_after_secs),
            ),
            Self::NoHealthyChannels(model) => single_meta_and_error_stream(
                meta,
                502,
                "UPSTREAM_ERROR",
                format!("No healthy upstream channels available for model '{model}'"),
                None,
            ),
            Self::Internal(msg) => {
                single_meta_and_error_stream(meta, 500, "INTERNAL_ERROR", msg, None)
            }
        }
    }
}

struct AdmittedRoute {
    pricing: ModelPricingDto,
    inflight_permit: InFlightPermit,
    candidates: Vec<UpstreamCandidate>,
}

fn extract_bounded_body(body: Result<Bytes, BytesRejection>) -> Result<Bytes, ProxyAdmissionError> {
    match body {
        Ok(b) => Ok(b),
        Err(rej) if rej.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            Err(ProxyAdmissionError::PayloadTooLarge)
        }
        Err(_) => Err(ProxyAdmissionError::BadRequest(
            "Failed to read request body".to_string(),
        )),
    }
}

fn compute_estimated_input_cost_nano_usd(
    preflight_input_bytes: usize,
    input_nano_per_1m: i64,
) -> i64 {
    let est_tokens = estimate_tokens_from_bytes(preflight_input_bytes);
    ceil_token_cost_nano_usd(est_tokens, input_nano_per_1m.max(0)).unwrap_or(i64::MAX)
}

async fn preflight_vkey_wallet(
    state: &AppState,
    vkey: &AuthenticatedVirtualKey,
) -> Result<i64, ProxyAdmissionError> {
    let balance_nano_usd = match auth::get_user_balance_and_status(&state.db.reader, &vkey.user_id)
        .await
    {
        Ok(Some((UserStatus::Active, bal))) => bal,
        Ok(Some((UserStatus::Disabled, _))) => return Err(ProxyAdmissionError::AccountDisabled),
        Ok(None) => return Err(ProxyAdmissionError::AccountNotFound),
        Err(err) => {
            tracing::error!(error = %err, "failed querying user balance for proxy preflight");
            return Err(ProxyAdmissionError::Internal(
                "Internal database error".to_string(),
            ));
        }
    };

    if let Err(quota_err) = check_two_tier_quota(
        balance_nano_usd,
        vkey.quota_limit_nano_usd,
        vkey.quota_used_nano_usd,
    ) {
        return Err(ProxyAdmissionError::InsufficientQuota(
            quota_err.into_openai_error().message,
        ));
    }

    Ok(balance_nano_usd)
}

async fn authenticate_data_plane_subkey(
    state: &AppState,
    headers: &HeaderMap,
) -> Result<(AuthenticatedVirtualKey, i64), ProxyAdmissionError> {
    let raw_token = extract_bearer_token(headers)
        .map_err(|err| ProxyAdmissionError::InvalidApiKey(err.message))?;
    let now = now_ms();
    let vkey = keys::authenticate_bearer_key(&state.db.reader, raw_token, now)
        .await
        .map_err(|err| {
            let oa = err.into_openai_error();
            match oa.status {
                StatusCode::TOO_MANY_REQUESTS => ProxyAdmissionError::InsufficientQuota(oa.message),
                StatusCode::INTERNAL_SERVER_ERROR => ProxyAdmissionError::Internal(oa.message),
                _ => ProxyAdmissionError::InvalidApiKey(oa.message),
            }
        })?;
    let balance_nano_usd = preflight_vkey_wallet(state, &vkey).await?;
    Ok((vkey, balance_nano_usd))
}

async fn admit_model_quota_and_rate(
    state: &AppState,
    vkey: &AuthenticatedVirtualKey,
    balance_nano_usd: i64,
    logical_model: &str,
    preflight_input_bytes: usize,
) -> Result<(ModelPricingDto, InFlightPermit), ProxyAdmissionError> {
    if !is_model_allowed(&vkey.allowed_models, logical_model) {
        return Err(ProxyAdmissionError::ModelNotAllowed(
            logical_model.to_string(),
        ));
    }

    let pricing: ModelPricingDto =
        match channels::get_model_pricing(&state.db.reader, logical_model).await {
            Ok(Some(p)) if p.enabled => p,
            Ok(_) => {
                return Err(ProxyAdmissionError::ModelNotFound(
                    logical_model.to_string(),
                ));
            }
            Err(err) => {
                tracing::error!(error = %err, "failed querying model pricing");
                return Err(ProxyAdmissionError::Internal(
                    "Internal database error".to_string(),
                ));
            }
        };

    let estimated_input_cost_nano_usd =
        compute_estimated_input_cost_nano_usd(preflight_input_bytes, pricing.input_nano_per_1m);

    let inflight_permit = state
        .inflight_limiter
        .try_acquire(
            &vkey.user_id,
            &vkey.id,
            balance_nano_usd,
            vkey.quota_limit_nano_usd,
            vkey.quota_used_nano_usd,
            state.config.max_user_inflight,
            state.config.inflight_reserve_nano_usd,
            estimated_input_cost_nano_usd,
        )
        .map_err(|rej| match rej {
            InFlightRejection::TooManyConcurrentRequests => ProxyAdmissionError::RateLimited {
                message: "Too many concurrent in-flight requests for this account".to_string(),
                retry_after_secs: 1,
            },
            InFlightRejection::InsufficientWalletBalance => ProxyAdmissionError::InsufficientQuota(
                "Insufficient wallet balance to cover in-flight and estimated input cost"
                    .to_string(),
            ),
            InFlightRejection::InsufficientVirtualKeyQuota => {
                ProxyAdmissionError::InsufficientQuota(
                    "Virtual key quota insufficient to cover in-flight and estimated input cost"
                        .to_string(),
                )
            }
        })?;

    if let Err(retry_after_secs) = state.rate_limiter.check(&vkey.id, vkey.rpm_limit) {
        return Err(ProxyAdmissionError::RateLimited {
            message: format!("Virtual key rate limit ({} RPM) exceeded", vkey.rpm_limit),
            retry_after_secs,
        });
    }

    Ok((pricing, inflight_permit))
}

async fn admit_model_and_select_candidates(
    state: &AppState,
    vkey: &AuthenticatedVirtualKey,
    balance_nano_usd: i64,
    logical_model: &str,
    required_protocol: ChannelProtocol,
    preflight_input_bytes: usize,
) -> Result<AdmittedRoute, ProxyAdmissionError> {
    let (pricing, inflight_permit) = admit_model_quota_and_rate(
        state,
        vkey,
        balance_nano_usd,
        logical_model,
        preflight_input_bytes,
    )
    .await?;

    let candidates = channels::select_candidates_for_model(
        &state.db.reader,
        &state.config.master_key,
        &state.router_state,
        logical_model,
        required_protocol,
        now_ms(),
        MAX_CANDIDATE_ATTEMPTS,
    )
    .await
    .map_err(|err| {
        tracing::error!(error = %err.message, "candidate selection failed");
        ProxyAdmissionError::Internal("Failed to select upstream route".to_string())
    })?;

    if candidates.is_empty() {
        return Err(ProxyAdmissionError::NoHealthyChannels(
            logical_model.to_string(),
        ));
    }

    Ok(AdmittedRoute {
        pricing,
        inflight_permit,
        candidates,
    })
}

async fn admit_playground_route(
    state: &AppState,
    vkey: &AuthenticatedVirtualKey,
    balance_nano_usd: i64,
    logical_model: &str,
    preflight_input_bytes: usize,
) -> Result<(AdmittedRoute, ChannelProtocol), ProxyAdmissionError> {
    let (pricing, inflight_permit) = admit_model_quota_and_rate(
        state,
        vkey,
        balance_nano_usd,
        logical_model,
        preflight_input_bytes,
    )
    .await?;

    let now = now_ms();
    let oa_candidates = channels::select_candidates_for_model(
        &state.db.reader,
        &state.config.master_key,
        &state.router_state,
        logical_model,
        ChannelProtocol::Openai,
        now,
        MAX_CANDIDATE_ATTEMPTS,
    )
    .await
    .map_err(|err| {
        tracing::error!(error = %err.message, "playground openai candidate selection failed");
        ProxyAdmissionError::Internal("Failed to select upstream route".to_string())
    })?;

    if !oa_candidates.is_empty() {
        return Ok((
            AdmittedRoute {
                pricing,
                inflight_permit,
                candidates: oa_candidates,
            },
            ChannelProtocol::Openai,
        ));
    }

    let ant_candidates = channels::select_candidates_for_model(
        &state.db.reader,
        &state.config.master_key,
        &state.router_state,
        logical_model,
        ChannelProtocol::Anthropic,
        now,
        MAX_CANDIDATE_ATTEMPTS,
    )
    .await
    .map_err(|err| {
        tracing::error!(error = %err.message, "playground anthropic candidate selection failed");
        ProxyAdmissionError::Internal("Failed to select upstream route".to_string())
    })?;

    if ant_candidates.is_empty() {
        return Err(ProxyAdmissionError::NoHealthyChannels(
            logical_model.to_string(),
        ));
    }

    Ok((
        AdmittedRoute {
            pricing,
            inflight_permit,
            candidates: ant_candidates,
        },
        ChannelProtocol::Anthropic,
    ))
}

fn json_ok_response(body: Bytes) -> Response {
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

struct CompletionDispatchSpec {
    request_started: Instant,
    request_id: String,
    logical_model: String,
    is_stream: bool,
    prompt_bytes: usize,
    raw_body: Map<String, Value>,
    endpoint: UpstreamEndpoint,
    non_stream_parser: fn(&[u8]) -> ParsedNonStreamCompletion,
    error_as_anthropic: bool,
}

async fn dispatch_and_settle_completion(
    state: AppState,
    vkey: AuthenticatedVirtualKey,
    route: AdmittedRoute,
    spec: CompletionDispatchSpec,
) -> Response {
    let AdmittedRoute {
        pricing,
        inflight_permit,
        candidates,
    } = route;
    let sse_protocol = spec.endpoint.sse_protocol();
    let last_candidate_meta = candidates
        .last()
        .map(|c| (c.channel_id.clone(), c.channel_name.clone()));

    let dispatched =
        match dispatch_with_failover(&state, &candidates, &spec.raw_body, spec.endpoint).await {
            Ok(ok) => ok,
            Err((openai_err, failover_attempts)) => {
                drop(inflight_permit);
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
                        request_id: spec.request_id,
                        user_id: vkey.user_id,
                        virtual_key_id: vkey.id,
                        virtual_key_mask: vkey.key_mask,
                        channel_id,
                        channel_name,
                        logical_model: spec.logical_model,
                        is_stream: spec.is_stream,
                        status_code: status_i64,
                        error_code: err_code,
                        duration_ms: elapsed_ms(spec.request_started),
                        failover_attempts,
                    },
                )
                .await;
                return if spec.error_as_anthropic {
                    AnthropicError::from_openai_error(openai_err).into_response()
                } else {
                    openai_err.into_response()
                };
            }
        };

    match dispatched.success {
        UpstreamAttemptSuccess::NonStream { body, ttft_ms } => {
            let parsed_ns = (spec.non_stream_parser)(&body);
            let settle_res = settle_completed_request(
                &state,
                SettlementInput {
                    request_id: spec.request_id,
                    user_id: vkey.user_id,
                    virtual_key_id: vkey.id,
                    virtual_key_mask: vkey.key_mask,
                    channel_id: dispatched.winner.channel_id,
                    channel_name: dispatched.winner.channel_name,
                    channel_key_id: dispatched.winner.channel_key_id,
                    logical_model: spec.logical_model,
                    input_nano_per_1m: pricing.input_nano_per_1m,
                    cached_input_nano_per_1m: pricing.cached_input_nano_per_1m,
                    output_nano_per_1m: pricing.output_nano_per_1m,
                    is_stream: false,
                    prompt_bytes: spec.prompt_bytes,
                    emitted_completion_bytes: parsed_ns.completion_bytes,
                    exact_usage: parsed_ns.exact_usage,
                    partial_prompt_usage: None,
                    ttft_ms,
                    duration_ms: elapsed_ms(spec.request_started),
                    failover_attempts: dispatched.failover_attempts,
                    error_code: None,
                },
            )
            .await;
            drop(inflight_permit);

            if let Err(err) = settle_res {
                tracing::error!(error = %err.message, "non-stream settlement failed");
                return if spec.error_as_anthropic {
                    AnthropicError::api_error(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "Failed to settle request usage",
                    )
                    .into_response()
                } else {
                    OpenAiError::internal("Failed to settle request usage").into_response()
                };
            }

            json_ok_response(body)
        }
        UpstreamAttemptSuccess::Stream {
            first_chunk,
            rest,
            ttft_ms,
        } => {
            let stream_ctx = StreamSettlementContext {
                request_id: spec.request_id,
                user_id: vkey.user_id,
                virtual_key_id: vkey.id,
                virtual_key_mask: vkey.key_mask,
                channel_id: dispatched.winner.channel_id,
                channel_name: dispatched.winner.channel_name,
                channel_key_id: dispatched.winner.channel_key_id,
                logical_model: spec.logical_model,
                input_nano_per_1m: pricing.input_nano_per_1m,
                cached_input_nano_per_1m: pricing.cached_input_nano_per_1m,
                output_nano_per_1m: pricing.output_nano_per_1m,
                prompt_bytes: spec.prompt_bytes,
                ttft_ms,
                failover_attempts: dispatched.failover_attempts,
                request_started: spec.request_started,
            };

            let settling_stream = SettlingByteStream::new(
                state,
                stream_ctx,
                inflight_permit,
                sse_protocol,
                first_chunk,
                rest,
            );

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

pub(super) async fn chat_completions_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let request_started = Instant::now();
    let request_id = extract_request_id(&extensions).unwrap_or_else(generate_request_id);

    let (vkey, balance_nano_usd) = match authenticate_data_plane_subkey(&state, &headers).await {
        Ok(pair) => pair,
        Err(err) => return err.into_openai_error().into_response(),
    };

    let body = match extract_bounded_body(body) {
        Ok(b) => b,
        Err(err) => return err.into_openai_error().into_response(),
    };

    let parsed_req = match parse_chat_completions_request(&body) {
        Ok(req) => req,
        Err(err) => return err.into_response(),
    };

    let route = match admit_model_and_select_candidates(
        &state,
        &vkey,
        balance_nano_usd,
        &parsed_req.logical_model,
        ChannelProtocol::Openai,
        parsed_req.preflight_input_bytes,
    )
    .await
    {
        Ok(route) => route,
        Err(err) => return err.into_openai_error().into_response(),
    };

    dispatch_and_settle_completion(
        state,
        vkey,
        route,
        CompletionDispatchSpec {
            request_started,
            request_id,
            logical_model: parsed_req.logical_model,
            is_stream: parsed_req.is_stream,
            prompt_bytes: parsed_req.prompt_bytes,
            raw_body: parsed_req.raw_body,
            endpoint: UpstreamEndpoint::ChatCompletions {
                is_stream: parsed_req.is_stream,
            },
            non_stream_parser: extract_non_stream_usage_and_deltas,
            error_as_anthropic: false,
        },
    )
    .await
}

pub(super) async fn responses_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let request_started = Instant::now();
    let request_id = extract_request_id(&extensions).unwrap_or_else(generate_request_id);

    let (vkey, balance_nano_usd) = match authenticate_data_plane_subkey(&state, &headers).await {
        Ok(pair) => pair,
        Err(err) => return err.into_openai_error().into_response(),
    };

    let body = match extract_bounded_body(body) {
        Ok(b) => b,
        Err(err) => return err.into_openai_error().into_response(),
    };

    let parsed_req = match parse_responses_request(&body) {
        Ok(req) => req,
        Err(err) => return err.into_response(),
    };

    let route = match admit_model_and_select_candidates(
        &state,
        &vkey,
        balance_nano_usd,
        &parsed_req.logical_model,
        ChannelProtocol::Openai,
        parsed_req.preflight_input_bytes,
    )
    .await
    {
        Ok(route) => route,
        Err(err) => return err.into_openai_error().into_response(),
    };

    dispatch_and_settle_completion(
        state,
        vkey,
        route,
        CompletionDispatchSpec {
            request_started,
            request_id,
            logical_model: parsed_req.logical_model,
            is_stream: parsed_req.is_stream,
            prompt_bytes: parsed_req.prompt_bytes,
            raw_body: parsed_req.raw_body,
            endpoint: UpstreamEndpoint::Responses {
                is_stream: parsed_req.is_stream,
            },
            non_stream_parser: extract_responses_non_stream_usage_and_deltas,
            error_as_anthropic: false,
        },
    )
    .await
}

pub(super) async fn anthropic_messages_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let request_started = Instant::now();
    let request_id = extract_request_id(&extensions).unwrap_or_else(generate_request_id);

    let (vkey, balance_nano_usd) = match authenticate_data_plane_subkey(&state, &headers).await {
        Ok(pair) => pair,
        Err(err) => return err.into_anthropic_error().into_response(),
    };

    let body = match extract_bounded_body(body) {
        Ok(b) => b,
        Err(err) => return err.into_anthropic_error().into_response(),
    };

    let parsed_req = match parse_anthropic_messages_request(&body) {
        Ok(req) => req,
        Err(err) => return err.into_response(),
    };

    let (anthropic_version, anthropic_beta) = extract_anthropic_forward_headers(&headers);

    let route = match admit_model_and_select_candidates(
        &state,
        &vkey,
        balance_nano_usd,
        &parsed_req.logical_model,
        ChannelProtocol::Anthropic,
        parsed_req.preflight_input_bytes,
    )
    .await
    {
        Ok(route) => route,
        Err(err) => return err.into_anthropic_error().into_response(),
    };

    dispatch_and_settle_completion(
        state,
        vkey,
        route,
        CompletionDispatchSpec {
            request_started,
            request_id,
            logical_model: parsed_req.logical_model,
            is_stream: parsed_req.is_stream,
            prompt_bytes: parsed_req.prompt_bytes,
            raw_body: parsed_req.raw_body,
            endpoint: UpstreamEndpoint::AnthropicMessages {
                is_stream: parsed_req.is_stream,
                anthropic_version,
                anthropic_beta,
            },
            non_stream_parser: extract_anthropic_non_stream_usage_and_deltas,
            error_as_anthropic: true,
        },
    )
    .await
}

pub(super) async fn anthropic_count_tokens_handler(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let raw_token = match extract_bearer_token(&headers) {
        Ok(tok) => tok,
        Err(err) => return AnthropicError::from_openai_error(err).into_response(),
    };

    let vkey = match keys::authenticate_bearer_key(&state.db.reader, raw_token, now_ms()).await {
        Ok(vk) => vk,
        Err(err) => {
            return AnthropicError::from_openai_error(err.into_openai_error()).into_response();
        }
    };

    match auth::get_user_balance_and_status(&state.db.reader, &vkey.user_id).await {
        Ok(Some((UserStatus::Active, _))) => {}
        Ok(Some((UserStatus::Disabled, _))) => {
            return ProxyAdmissionError::AccountDisabled
                .into_anthropic_error()
                .into_response();
        }
        Ok(None) => {
            return ProxyAdmissionError::AccountNotFound
                .into_anthropic_error()
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "failed querying user status for count_tokens");
            return ProxyAdmissionError::Internal("Internal database error".to_string())
                .into_anthropic_error()
                .into_response();
        }
    }

    let body = match extract_bounded_body(body) {
        Ok(b) => b,
        Err(err) => return err.into_anthropic_error().into_response(),
    };

    let parsed_req = match parse_anthropic_count_tokens_request(&body) {
        Ok(req) => req,
        Err(err) => return err.into_response(),
    };

    if !is_model_allowed(&vkey.allowed_models, &parsed_req.logical_model) {
        return ProxyAdmissionError::ModelNotAllowed(parsed_req.logical_model)
            .into_anthropic_error()
            .into_response();
    }

    match channels::get_model_pricing(&state.db.reader, &parsed_req.logical_model).await {
        Ok(Some(p)) if p.enabled => {}
        Ok(_) => {
            return ProxyAdmissionError::ModelNotFound(parsed_req.logical_model)
                .into_anthropic_error()
                .into_response();
        }
        Err(err) => {
            tracing::error!(error = %err, "failed querying model pricing for count_tokens");
            return ProxyAdmissionError::Internal("Internal database error".to_string())
                .into_anthropic_error()
                .into_response();
        }
    }

    if let Err(retry_after_secs) = state.rate_limiter.check(&vkey.id, vkey.rpm_limit) {
        return ProxyAdmissionError::RateLimited {
            message: format!("Virtual key rate limit ({} RPM) exceeded", vkey.rpm_limit),
            retry_after_secs,
        }
        .into_anthropic_error()
        .into_response();
    }

    let candidates = match channels::select_candidates_for_model(
        &state.db.reader,
        &state.config.master_key,
        &state.router_state,
        &parsed_req.logical_model,
        ChannelProtocol::Anthropic,
        now_ms(),
        MAX_CANDIDATE_ATTEMPTS,
    )
    .await
    {
        Ok(c) => c,
        Err(err) => {
            tracing::error!(error = %err.message, "candidate selection failed for count_tokens");
            return ProxyAdmissionError::Internal("Failed to select upstream route".to_string())
                .into_anthropic_error()
                .into_response();
        }
    };

    if candidates.is_empty() {
        return ProxyAdmissionError::NoHealthyChannels(parsed_req.logical_model)
            .into_anthropic_error()
            .into_response();
    }

    let (anthropic_version, anthropic_beta) = extract_anthropic_forward_headers(&headers);
    let mut saw_unsupported_or_mock = false;
    let mut last_provider_err = String::from("All upstream providers failed to count tokens");

    for candidate in &candidates {
        let normalized_url = match ssrf::validate_upstream_url(
            &candidate.base_url,
            state.config.allow_private_upstream,
            state.config.dev,
        ) {
            Ok(url) => url,
            Err(ssrf_err) => {
                last_provider_err = redact_upstream_error_with_secret(
                    &ssrf_err.to_string(),
                    Some(candidate.api_key.expose_secret()),
                );
                continue;
            }
        };

        if normalized_url.starts_with("mock://") {
            if state.config.dev {
                saw_unsupported_or_mock = true;
                break;
            }
            continue;
        }

        let outbound_body = match build_anthropic_upstream_payload(
            &parsed_req.raw_body,
            &candidate.upstream_model,
            None,
        ) {
            Ok(bytes) => bytes,
            Err(err) => return AnthropicError::from_openai_error(err).into_response(),
        };

        let endpoint_url =
            channels::build_anthropic_endpoint_url(&normalized_url, "messages/count_tokens");
        let client = state.outbound_http_client(candidate.use_outbound_proxy);
        let timeout_dur = Duration::from_millis(
            u64::try_from(candidate.timeout_ms.clamp(1_000, 30_000)).unwrap_or(15_000),
        );

        let mut req_builder = client
            .post(&endpoint_url)
            .header("x-api-key", candidate.api_key.expose_secret())
            .header("anthropic-version", &anthropic_version)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(outbound_body);
        if let Some(beta) = &anthropic_beta {
            req_builder = req_builder.header("anthropic-beta", beta);
        }

        let resp = match tokio::time::timeout(timeout_dur, req_builder.send()).await {
            Ok(Ok(r)) => r,
            Ok(Err(err)) => {
                let safe_err = err.without_url();
                last_provider_err = redact_upstream_error_with_secret(
                    &format!("upstream connection failed: {safe_err}"),
                    Some(candidate.api_key.expose_secret()),
                );
                continue;
            }
            Err(_) => {
                last_provider_err = format!(
                    "upstream count_tokens timed out after {}ms",
                    timeout_dur.as_millis()
                );
                continue;
            }
        };

        let status = resp.status();
        let code = status.as_u16();
        if status.is_success() {
            let mut stream = resp.bytes_stream();
            let mut buf = Vec::new();
            let read_res = tokio::time::timeout(timeout_dur, async {
                while let Some(item) = stream.next().await {
                    let chunk = item.map_err(|e| e.without_url().to_string())?;
                    if buf.len().saturating_add(chunk.len()) > MAX_NON_STREAM_RESPONSE_BYTES {
                        return Err("count_tokens response exceeded maximum size".to_string());
                    }
                    buf.extend_from_slice(&chunk);
                }
                Ok::<(), String>(())
            })
            .await;

            match read_res {
                Ok(Ok(())) => return json_ok_response(Bytes::from(buf)),
                Ok(Err(e)) => {
                    last_provider_err = redact_upstream_error_with_secret(
                        &e,
                        Some(candidate.api_key.expose_secret()),
                    );
                }
                Err(_) => {
                    last_provider_err = "upstream count_tokens body read timed out".to_string();
                }
            }
            continue;
        }

        if matches!(code, 404 | 501) {
            saw_unsupported_or_mock = true;
            continue;
        }

        if matches!(code, 400 | 405 | 409 | 413 | 415 | 422 | 451) {
            let err_text = resp.text().await.unwrap_or_default();
            let safe_msg = redact_upstream_error_with_secret(
                err_text.trim(),
                Some(candidate.api_key.expose_secret()),
            );
            let msg = if safe_msg.is_empty() {
                format!("Upstream returned HTTP {code}")
            } else {
                safe_msg
            };
            return if code == 413 {
                AnthropicError::request_too_large(msg).into_response()
            } else {
                AnthropicError::new(
                    StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST),
                    "invalid_request_error",
                    msg,
                )
                .into_response()
            };
        }

        last_provider_err = format!("Upstream returned HTTP {code}");
    }

    if saw_unsupported_or_mock {
        let estimated = estimate_tokens_from_bytes(parsed_req.prompt_bytes).max(1);
        let fallback = Bytes::from(json!({ "input_tokens": estimated }).to_string());
        return json_ok_response(fallback);
    }

    AnthropicError::api_error(StatusCode::BAD_GATEWAY, last_provider_err).into_response()
}

pub(super) async fn embeddings_handler(
    State(state): State<AppState>,
    extensions: Extensions,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Response {
    let request_started = Instant::now();
    let request_id = extract_request_id(&extensions).unwrap_or_else(generate_request_id);

    let (vkey, balance_nano_usd) = match authenticate_data_plane_subkey(&state, &headers).await {
        Ok(pair) => pair,
        Err(err) => return err.into_openai_error().into_response(),
    };

    let body = match extract_bounded_body(body) {
        Ok(b) => b,
        Err(err) => return err.into_openai_error().into_response(),
    };

    let parsed_req = match parse_embeddings_request(&body) {
        Ok(req) => req,
        Err(err) => return err.into_response(),
    };

    let AdmittedRoute {
        pricing,
        inflight_permit,
        candidates,
    } = match admit_model_and_select_candidates(
        &state,
        &vkey,
        balance_nano_usd,
        &parsed_req.logical_model,
        ChannelProtocol::Openai,
        parsed_req.preflight_input_bytes,
    )
    .await
    {
        Ok(route) => route,
        Err(err) => return err.into_openai_error().into_response(),
    };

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
                    partial_prompt_usage: None,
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

            json_ok_response(body)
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
    force_close: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    accumulator: SseUsageAccumulator,
    settlement_handle: Option<JoinHandle<Result<(SettlementOutcome, i64), ApiError>>>,
    settled: bool,
}

impl PlaygroundActiveStream {
    fn new(
        state: AppState,
        ctx: StreamSettlementContext,
        inflight_permit: InFlightPermit,
        sse_protocol: SseProtocol,
        meta_event: PlaygroundStreamEvent,
        first_chunk: Bytes,
        rest: BoxByteStream,
    ) -> Self {
        let mut accumulator = SseUsageAccumulator::with_protocol(sse_protocol);
        let mut pending_events = VecDeque::new();
        pending_events.push_back(meta_event);

        if !first_chunk.is_empty() {
            for delta in accumulator.feed_bytes(&first_chunk) {
                pending_events.push_back(delta_to_playground_event(delta));
            }
        }

        let ttft_ms = ctx.ttft_ms;
        let force_close = state.subscribe_force_close_streams();
        Self {
            state,
            ctx: Some(ctx),
            inflight_permit: Some(inflight_permit),
            ttft_ms,
            pending_events,
            terminal_error: None,
            upstream: Some(rest),
            force_close: Some(force_close),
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
        self.force_close = None;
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
            partial_prompt_usage: self.accumulator.partial_prompt_usage(),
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
        let settlement_guard = state.track_settlement();
        Some(rt.spawn(async move {
            let _settlement_guard = settlement_guard;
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

            if let Some(fc) = this.force_close.as_mut()
                && fc.as_mut().poll(cx).is_ready()
            {
                this.force_close = None;
                this.terminal_error = Some(PlaygroundStreamEvent::Error {
                    status: 503,
                    code: "SERVER_SHUTTING_DOWN".to_string(),
                    message: "Gateway is shutting down; partial stream usage settled".to_string(),
                    retry_after_sec: Some(1),
                });
                this.settlement_handle =
                    this.spawn_settlement_once(Some("CLIENT_DISCONNECTED".to_string()));
                continue;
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

        let balance_nano_usd = match preflight_vkey_wallet(&state, &vkey).await {
            Ok(bal) => bal,
            Err(err) => return err.into_playground_stream(meta),
        };

        let messages_json: Vec<Value> = spec
            .messages
            .iter()
            .map(|m| json!({ "role": m.role, "content": m.content }))
            .collect();
        let prompt_bytes = extract_prompt_text_bytes(&messages_json);

        let mut oa_raw_body = Map::new();
        oa_raw_body.insert("model".to_string(), Value::String(logical_model.clone()));
        oa_raw_body.insert("messages".to_string(), Value::Array(messages_json));
        oa_raw_body.insert("stream".to_string(), Value::Bool(spec.stream));
        if let Some(max_toks) = spec.max_tokens {
            oa_raw_body.insert("max_tokens".to_string(), json!(max_toks));
        }
        if let Some(temp) = spec.temperature {
            oa_raw_body.insert("temperature".to_string(), json!(temp));
        }
        let preflight_input_bytes = prompt_bytes.max(measure_json_map_text_bytes(&oa_raw_body));

        let (
            AdmittedRoute {
                pricing,
                inflight_permit,
                candidates,
            },
            selected_protocol,
        ) = match admit_playground_route(
            &state,
            &vkey,
            balance_nano_usd,
            &logical_model,
            preflight_input_bytes,
        )
        .await
        {
            Ok(res) => res,
            Err(err) => return err.into_playground_stream(meta),
        };

        let (raw_body, endpoint) = match selected_protocol {
            ChannelProtocol::Openai => (
                oa_raw_body,
                UpstreamEndpoint::ChatCompletions {
                    is_stream: spec.stream,
                },
            ),
            ChannelProtocol::Anthropic => {
                let mut system_parts = Vec::new();
                let mut ant_messages = Vec::new();
                for m in &spec.messages {
                    if m.role.eq_ignore_ascii_case("system") {
                        if !m.content.trim().is_empty() {
                            system_parts.push(m.content.as_str());
                        }
                    } else {
                        let role = if m.role.eq_ignore_ascii_case("assistant") {
                            "assistant"
                        } else {
                            "user"
                        };
                        ant_messages.push(json!({ "role": role, "content": m.content }));
                    }
                }
                if ant_messages.is_empty() {
                    let fallback_content = if system_parts.is_empty() {
                        "Hello".to_string()
                    } else {
                        system_parts.join("\n\n")
                    };
                    system_parts.clear();
                    ant_messages.push(json!({ "role": "user", "content": fallback_content }));
                }
                let mut ant_body = Map::new();
                ant_body.insert("model".to_string(), Value::String(logical_model.clone()));
                ant_body.insert(
                    "max_tokens".to_string(),
                    json!(spec.max_tokens.unwrap_or(4_096).max(1)),
                );
                ant_body.insert("messages".to_string(), Value::Array(ant_messages));
                ant_body.insert("stream".to_string(), Value::Bool(spec.stream));
                if !system_parts.is_empty() {
                    ant_body.insert(
                        "system".to_string(),
                        Value::String(system_parts.join("\n\n")),
                    );
                }
                if let Some(temp) = spec.temperature {
                    ant_body.insert("temperature".to_string(), json!(temp));
                }
                (
                    ant_body,
                    UpstreamEndpoint::AnthropicMessages {
                        is_stream: spec.stream,
                        anthropic_version: "2023-06-01".to_string(),
                        anthropic_beta: None,
                    },
                )
            }
        };
        let sse_protocol = endpoint.sse_protocol();

        let last_candidate_meta = candidates
            .last()
            .map(|c| (c.channel_id.clone(), c.channel_name.clone()));

        let dispatched =
            match dispatch_with_failover(&state, &candidates, &raw_body, endpoint).await {
                Ok(ok) => ok,
                Err((openai_err, failover_attempts)) => {
                    drop(inflight_permit);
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
                let parsed_ns = match selected_protocol {
                    ChannelProtocol::Openai => extract_non_stream_usage_and_deltas(&body),
                    ChannelProtocol::Anthropic => {
                        extract_anthropic_non_stream_usage_and_deltas(&body)
                    }
                };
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
                        partial_prompt_usage: None,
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
                    sse_protocol,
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
