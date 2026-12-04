//! Pre-TTFT candidate failover dispatcher, SSRF-validated outbound HTTP client, and Drop-settling stream.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use axum::http::{StatusCode, header};
use bytes::Bytes;
use futures_util::{Stream, StreamExt, stream};
use serde_json::{Map, Value};
use tokio::task::JoinHandle;

use super::domain::{
    MAX_NON_STREAM_RESPONSE_BYTES, SseProtocol, SseUsageAccumulator,
    build_anthropic_upstream_payload, build_embeddings_upstream_payload,
    build_responses_upstream_payload, build_upstream_payload, redact_upstream_error_with_secret,
};
use super::mock_upstream::{
    BoxByteStream, MockEndpoint, UpstreamAttemptError, UpstreamAttemptSuccess, UpstreamFailureKind,
    UpstreamStreamError, execute_mock_candidate,
};
use super::settlement::{SettlementInput, settle_completed_request};
use crate::app::AppState;
use crate::features::channels::{self, UpstreamCandidate};
use crate::features::keys::InFlightPermit;
use crate::shared::error::{OpenAiError, now_ms};
use crate::shared::ssrf;

const MAX_UPSTREAM_ERROR_PREVIEW_BYTES: usize = 2_048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpstreamEndpoint {
    ChatCompletions {
        is_stream: bool,
    },
    Responses {
        is_stream: bool,
    },
    Embeddings,
    AnthropicMessages {
        is_stream: bool,
        anthropic_version: String,
        anthropic_beta: Option<String>,
    },
}

impl UpstreamEndpoint {
    pub(super) fn sse_protocol(&self) -> SseProtocol {
        match self {
            Self::ChatCompletions { .. } | Self::Embeddings => SseProtocol::OpenAiChat,
            Self::Responses { .. } => SseProtocol::OpenAiResponses,
            Self::AnthropicMessages { .. } => SseProtocol::AnthropicMessages,
        }
    }
}

pub(super) struct DispatchedUpstream {
    pub winner: UpstreamCandidate,
    pub failover_attempts: i64,
    pub success: UpstreamAttemptSuccess,
}

#[derive(Debug, Clone)]
pub(super) struct StreamSettlementContext {
    pub request_id: String,
    pub user_id: String,
    pub virtual_key_id: String,
    pub virtual_key_mask: String,
    pub channel_id: String,
    pub channel_name: String,
    pub channel_key_id: String,
    pub logical_model: String,
    pub input_nano_per_1m: i64,
    pub cached_input_nano_per_1m: Option<i64>,
    pub output_nano_per_1m: i64,
    pub prompt_bytes: usize,
    pub ttft_ms: i64,
    pub failover_attempts: i64,
    pub request_started: Instant,
}

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

fn parse_retry_after_header(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get(header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .and_then(|s| s.parse::<u64>().ok())
}

async fn read_bounded_response_body(
    resp: reqwest::Response,
    timeout_dur: Duration,
    max_bytes: usize,
    timeout_ms_cfg: i64,
    active_secret: Option<&str>,
) -> Result<Bytes, UpstreamAttemptError> {
    let mut stream = resp.bytes_stream();
    let read_fut = async {
        let mut buf = Vec::new();
        while let Some(item) = stream.next().await {
            let chunk = item.map_err(|err| {
                let safe_err = err.without_url();
                UpstreamAttemptError::provider_failure(
                    None,
                    None,
                    redact_upstream_error_with_secret(
                        &format!("failed reading upstream response body: {safe_err}"),
                        active_secret,
                    ),
                )
            })?;
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                return Err(UpstreamAttemptError::provider_failure(
                    None,
                    None,
                    format!(
                        "upstream non-stream response exceeded maximum limit of {max_bytes} bytes"
                    ),
                ));
            }
            buf.extend_from_slice(&chunk);
        }
        Ok(Bytes::from(buf))
    };

    match tokio::time::timeout(timeout_dur, read_fut).await {
        Ok(res) => res,
        Err(_) => Err(UpstreamAttemptError::timeout(format!(
            "upstream non-stream body timed out after {timeout_ms_cfg}ms"
        ))),
    }
}

async fn read_bounded_error_summary(
    resp: reqwest::Response,
    status: u16,
    active_secret: Option<&str>,
) -> String {
    let mut stream = resp.bytes_stream();
    let mut collected = Vec::new();
    let read_fut = async {
        while let Some(Ok(chunk)) = stream.next().await {
            let take = MAX_UPSTREAM_ERROR_PREVIEW_BYTES.saturating_sub(collected.len());
            if take == 0 {
                break;
            }
            collected.extend_from_slice(&chunk[..chunk.len().min(take)]);
            if collected.len() >= MAX_UPSTREAM_ERROR_PREVIEW_BYTES {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(2), read_fut).await;

    if let Ok(parsed) = serde_json::from_slice::<Value>(&collected)
        && let Some(msg) = parsed
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty())
    {
        return format!(
            "upstream HTTP {status}: {}",
            redact_upstream_error_with_secret(msg.trim(), active_secret)
        );
    }

    let preview = String::from_utf8_lossy(&collected);
    let trimmed = preview.trim();
    if trimmed.is_empty() {
        format!("upstream returned HTTP {status}")
    } else {
        format!(
            "upstream HTTP {status}: {}",
            redact_upstream_error_with_secret(trimmed, active_secret)
        )
    }
}

async fn execute_single_candidate(
    state: &AppState,
    candidate: &UpstreamCandidate,
    outbound_body: Vec<u8>,
    endpoint: &UpstreamEndpoint,
) -> Result<UpstreamAttemptSuccess, UpstreamAttemptError> {
    // 1. Synchronously validate URL scheme, credentials, blacklists, and IP literals (zero DNS I/O);
    //    domain DNS resolution and DNS-rebinding defense run once per TCP socket inside `SsrfSafeDnsResolver`.
    let normalized_url = ssrf::validate_upstream_url(
        &candidate.base_url,
        state.config.allow_private_upstream,
        state.config.dev,
    )
    .map_err(|ssrf_err| {
        UpstreamAttemptError::security_blocked(redact_upstream_error_with_secret(
            &ssrf_err.to_string(),
            Some(candidate.api_key.expose_secret()),
        ))
    })?;

    if normalized_url.starts_with("mock://") {
        let mock_ep = match *endpoint {
            UpstreamEndpoint::ChatCompletions { is_stream } => {
                MockEndpoint::ChatCompletions { is_stream }
            }
            UpstreamEndpoint::Responses { is_stream } => MockEndpoint::Responses { is_stream },
            UpstreamEndpoint::Embeddings => MockEndpoint::Embeddings,
            UpstreamEndpoint::AnthropicMessages { is_stream, .. } => {
                MockEndpoint::AnthropicMessages { is_stream }
            }
        };
        return execute_mock_candidate(state.config.dev, candidate, &outbound_body, mock_ep).await;
    }

    let timeout_dur = Duration::from_millis(
        u64::try_from(candidate.timeout_ms.clamp(1_000, 300_000)).unwrap_or(30_000),
    );
    let started = Instant::now();
    let client = state.outbound_http_client(candidate.use_outbound_proxy);

    let (req_builder, is_stream) = match endpoint {
        UpstreamEndpoint::ChatCompletions { is_stream } => {
            let endpoint_url = format!("{}/chat/completions", normalized_url.trim_end_matches('/'));
            (
                client.post(&endpoint_url).header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", candidate.api_key.expose_secret()),
                ),
                *is_stream,
            )
        }
        UpstreamEndpoint::Responses { is_stream } => {
            let endpoint_url = format!("{}/responses", normalized_url.trim_end_matches('/'));
            (
                client.post(&endpoint_url).header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", candidate.api_key.expose_secret()),
                ),
                *is_stream,
            )
        }
        UpstreamEndpoint::Embeddings => {
            let endpoint_url = format!("{}/embeddings", normalized_url.trim_end_matches('/'));
            (
                client.post(&endpoint_url).header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", candidate.api_key.expose_secret()),
                ),
                false,
            )
        }
        UpstreamEndpoint::AnthropicMessages {
            is_stream,
            anthropic_version,
            anthropic_beta,
        } => {
            let endpoint_url = channels::build_anthropic_endpoint_url(&normalized_url, "messages");
            let mut builder = client
                .post(&endpoint_url)
                .header("x-api-key", candidate.api_key.expose_secret())
                .header("anthropic-version", anthropic_version);
            if let Some(beta) = anthropic_beta {
                builder = builder.header("anthropic-beta", beta);
            }
            (builder, *is_stream)
        }
    };

    let send_fut = req_builder
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::ACCEPT,
            if is_stream {
                "text/event-stream"
            } else {
                "application/json"
            },
        )
        .body(outbound_body)
        .send();

    let resp = match tokio::time::timeout(timeout_dur, send_fut).await {
        Ok(Ok(r)) => r,
        Ok(Err(err)) => {
            if let Some(ssrf_err) = ssrf::contains_ssrf_error(&err) {
                return Err(UpstreamAttemptError::security_blocked(
                    redact_upstream_error_with_secret(
                        &ssrf_err.to_string(),
                        Some(candidate.api_key.expose_secret()),
                    ),
                ));
            }
            let status_code = err.status().map(|s| s.as_u16());
            let safe_err = err.without_url();
            let admin_summary = redact_upstream_error_with_secret(
                &format!("upstream connection failed: {safe_err}"),
                Some(candidate.api_key.expose_secret()),
            );
            return Err(UpstreamAttemptError::provider_failure(
                status_code,
                None,
                admin_summary,
            ));
        }
        Err(_) => {
            return Err(UpstreamAttemptError::timeout(format!(
                "upstream response headers timed out after {}ms",
                candidate.timeout_ms
            )));
        }
    };

    let status = resp.status();
    if !status.is_success() {
        let code = status.as_u16();
        let retry_after_secs = parse_retry_after_header(resp.headers());
        let admin_summary =
            read_bounded_error_summary(resp, code, Some(candidate.api_key.expose_secret())).await;
        match code {
            400 | 405 | 409 | 413 | 415 | 422 | 451 => {
                return Err(UpstreamAttemptError::client_request_error(
                    code,
                    retry_after_secs,
                    admin_summary,
                ));
            }
            404 => {
                return Err(UpstreamAttemptError::upstream_not_found(
                    retry_after_secs,
                    admin_summary,
                ));
            }
            _ => {
                return Err(UpstreamAttemptError::provider_failure(
                    Some(code),
                    retry_after_secs,
                    admin_summary,
                ));
            }
        }
    }

    let remaining_ttft = timeout_dur
        .saturating_sub(started.elapsed())
        .max(Duration::from_millis(50));

    if !is_stream {
        let body = read_bounded_response_body(
            resp,
            remaining_ttft,
            MAX_NON_STREAM_RESPONSE_BYTES,
            candidate.timeout_ms,
            Some(candidate.api_key.expose_secret()),
        )
        .await?;

        return Ok(UpstreamAttemptSuccess::NonStream {
            body,
            ttft_ms: elapsed_ms(started),
        });
    }

    // Streaming: await first non-empty byte chunk under TTFT timeout BEFORE committing 200 SSE
    let mut byte_stream = resp.bytes_stream();
    let first_chunk_res = tokio::time::timeout(remaining_ttft, async {
        while let Some(item) = byte_stream.next().await {
            match item {
                Ok(chunk) if chunk.is_empty() => continue,
                other => return Some(other),
            }
        }
        None
    })
    .await;

    let first_chunk = match first_chunk_res {
        Ok(Some(Ok(chunk))) => chunk,
        Ok(None) => {
            return Ok(UpstreamAttemptSuccess::Stream {
                first_chunk: Bytes::new(),
                rest: Box::pin(stream::empty()),
                ttft_ms: elapsed_ms(started),
            });
        }
        Ok(Some(Err(err))) => {
            let safe_err = err.without_url();
            let admin_summary = redact_upstream_error_with_secret(
                &format!("upstream stream failed before first chunk: {safe_err}"),
                Some(candidate.api_key.expose_secret()),
            );
            return Err(UpstreamAttemptError::provider_failure(
                None,
                None,
                admin_summary,
            ));
        }
        Err(_) => {
            return Err(UpstreamAttemptError::timeout(format!(
                "upstream first SSE chunk timed out after {}ms",
                candidate.timeout_ms
            )));
        }
    };

    let ttft_ms = elapsed_ms(started);
    let guarded_rest = stream::unfold(byte_stream, move |mut inner| async move {
        match tokio::time::timeout(timeout_dur, inner.next()).await {
            Ok(Some(Ok(bytes))) => Some((Ok(bytes), inner)),
            Ok(Some(Err(err))) => Some((
                Err(UpstreamStreamError::Interrupted(
                    err.without_url().to_string(),
                )),
                inner,
            )),
            Ok(None) => None,
            Err(_) => Some((Err(UpstreamStreamError::TimedOut), inner)),
        }
    });

    Ok(UpstreamAttemptSuccess::Stream {
        first_chunk,
        rest: Box::pin(guarded_rest),
        ttft_ms,
    })
}

pub(super) async fn dispatch_with_failover(
    state: &AppState,
    candidates: &[UpstreamCandidate],
    raw_body: &Map<String, Value>,
    endpoint: UpstreamEndpoint,
) -> Result<DispatchedUpstream, (OpenAiError, i64)> {
    let mut last_client_message =
        String::from("All upstream providers failed to serve the request");

    for (idx, candidate) in candidates.iter().enumerate() {
        let failover_so_far = i64::try_from(idx).unwrap_or(0);
        let outbound_body = match &endpoint {
            UpstreamEndpoint::ChatCompletions { is_stream } => build_upstream_payload(
                raw_body,
                &candidate.upstream_model,
                *is_stream,
                candidate.inject_include_usage,
            ),
            UpstreamEndpoint::Responses { is_stream } => {
                build_responses_upstream_payload(raw_body, &candidate.upstream_model, *is_stream)
            }
            UpstreamEndpoint::Embeddings => {
                build_embeddings_upstream_payload(raw_body, &candidate.upstream_model)
            }
            UpstreamEndpoint::AnthropicMessages { is_stream, .. } => {
                build_anthropic_upstream_payload(
                    raw_body,
                    &candidate.upstream_model,
                    Some(*is_stream),
                )
            }
        };
        let outbound_body = match outbound_body {
            Ok(bytes) => bytes,
            Err(err) => return Err((err, failover_so_far)),
        };

        match execute_single_candidate(state, candidate, outbound_body, &endpoint).await {
            Ok(success) => {
                return Ok(DispatchedUpstream {
                    winner: candidate.clone(),
                    failover_attempts: failover_so_far,
                    success,
                });
            }
            Err(attempt_err) => match attempt_err.kind {
                UpstreamFailureKind::ClientRequestError => {
                    let code_u16 = attempt_err.status_code.unwrap_or(400);
                    let err = if code_u16 == 413 {
                        OpenAiError::new(
                            StatusCode::PAYLOAD_TOO_LARGE,
                            "invalid_request_error",
                            "request_too_large",
                            attempt_err.client_message,
                        )
                    } else {
                        OpenAiError::new(
                            StatusCode::from_u16(code_u16).unwrap_or(StatusCode::BAD_REQUEST),
                            "invalid_request_error",
                            "invalid_request_error",
                            attempt_err.client_message,
                        )
                    };
                    return Err((err, failover_so_far));
                }
                UpstreamFailureKind::UpstreamNotFound => {
                    last_client_message = attempt_err.client_message;
                    if let Err(record_err) = channels::record_upstream_key_diagnostic_error(
                        &state.db,
                        &candidate.channel_key_id,
                        &attempt_err.admin_summary,
                        now_ms(),
                    )
                    .await
                    {
                        tracing::warn!(
                            channel_key_id = %candidate.channel_key_id,
                            error = %record_err.message,
                            "failed to record upstream key 404 diagnostic"
                        );
                    }
                }
                UpstreamFailureKind::ProviderFailure => {
                    last_client_message = attempt_err.client_message;
                    if let Err(record_err) = channels::record_upstream_key_failure(
                        &state.db,
                        &candidate.channel_key_id,
                        attempt_err.status_code,
                        attempt_err.retry_after_secs,
                        &attempt_err.admin_summary,
                        now_ms(),
                    )
                    .await
                    {
                        tracing::warn!(
                            channel_key_id = %candidate.channel_key_id,
                            error = %record_err.message,
                            "failed to record upstream key cooldown"
                        );
                    }
                }
            },
        }
    }

    let total_failovers = i64::try_from(candidates.len().saturating_sub(1)).unwrap_or(0);
    Err((
        OpenAiError::upstream_error(last_client_message),
        total_failovers,
    ))
}

/// Zero-buffering SSE pass-through stream wrapper for `/v1/chat/completions`.
///
/// Guarantees:
/// 1. Every upstream byte chunk is forwarded downstream immediately without full-stream buffering.
/// 2. On clean EOF or midstream upstream interruption, drops the upstream socket and awaits the
///    `< 5ms` `BEGIN IMMEDIATE` settlement task before yielding stream termination (`None`).
/// 3. On early client disconnect (`Drop`), immediately drops the upstream `reqwest`/`mock` stream
///    to halt upstream token generation and spawns instant settlement for already-emitted bytes.
pub(super) struct SettlingByteStream {
    state: AppState,
    ctx: Option<StreamSettlementContext>,
    inflight_permit: Option<InFlightPermit>,
    first_chunk: Option<Bytes>,
    upstream: Option<BoxByteStream>,
    force_close: Option<Pin<Box<dyn Future<Output = ()> + Send>>>,
    accumulator: SseUsageAccumulator,
    settlement_handle: Option<JoinHandle<()>>,
    settled: bool,
}

impl SettlingByteStream {
    pub(super) fn new(
        state: AppState,
        ctx: StreamSettlementContext,
        inflight_permit: InFlightPermit,
        sse_protocol: SseProtocol,
        first_chunk: Bytes,
        rest: BoxByteStream,
    ) -> Self {
        let force_close = state.subscribe_force_close_streams();
        Self {
            state,
            ctx: Some(ctx),
            inflight_permit: Some(inflight_permit),
            first_chunk: (!first_chunk.is_empty()).then_some(first_chunk),
            upstream: Some(rest),
            force_close: Some(force_close),
            accumulator: SseUsageAccumulator::with_protocol(sse_protocol),
            settlement_handle: None,
            settled: false,
        }
    }

    fn spawn_settlement_once(&mut self, error_code: Option<String>) -> Option<JoinHandle<()>> {
        if self.settled {
            return None;
        }
        self.settled = true;
        self.upstream = None;
        self.force_close = None;
        let _ = self.accumulator.finish();
        let permit = self.inflight_permit.take();

        let ctx = self.ctx.take()?;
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
            duration_ms: elapsed_ms(ctx.request_started),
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
            if let Err(err) = res {
                tracing::error!(error = %err.message, "post-stream atomic settlement failed");
            }
        }))
    }
}

impl Stream for SettlingByteStream {
    type Item = Result<Bytes, std::io::Error>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();

        loop {
            if let Some(handle) = this.settlement_handle.as_mut() {
                return match Pin::new(handle).poll(cx) {
                    Poll::Pending => Poll::Pending,
                    Poll::Ready(_) => {
                        this.settlement_handle = None;
                        Poll::Ready(None)
                    }
                };
            }

            if this.settled {
                return Poll::Ready(None);
            }

            if let Some(first) = this.first_chunk.take() {
                let _ = this.accumulator.feed_bytes(&first);
                return Poll::Ready(Some(Ok(first)));
            }

            if let Some(fc) = this.force_close.as_mut()
                && fc.as_mut().poll(cx).is_ready()
            {
                this.force_close = None;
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
                    let _ = this.accumulator.feed_bytes(&chunk);
                    return Poll::Ready(Some(Ok(chunk)));
                }
                Poll::Ready(Some(Err(err))) => {
                    let code = match err {
                        UpstreamStreamError::TimedOut => "UPSTREAM_STREAM_TIMEOUT",
                        UpstreamStreamError::Interrupted(_) => "UPSTREAM_STREAM_INTERRUPTED",
                    };
                    this.settlement_handle = this.spawn_settlement_once(Some(code.to_string()));
                }
                Poll::Ready(None) => {
                    this.settlement_handle = this.spawn_settlement_once(None);
                }
            }
        }
    }
}

impl Drop for SettlingByteStream {
    fn drop(&mut self) {
        // Immediately drop upstream byte stream so reqwest closes/resets the upstream socket
        self.upstream = None;
        if !self.settled {
            let _ = self.spawn_settlement_once(Some("CLIENT_DISCONNECTED".to_string()));
        }
    }
}
