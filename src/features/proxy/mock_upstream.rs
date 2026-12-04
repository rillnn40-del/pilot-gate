//! Deterministic in-process `mock://` upstream simulator (`--dev` / test mode only).
//!
//! Security boundary (Hard Invariant #5): strictly requires `dev_enabled == true`; refuses all
//! `mock://` URLs fail-closed when running in production mode.

use std::collections::VecDeque;
use std::pin::Pin;
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::{Stream, stream};
use serde_json::{Value, json};
use url::Url;

use super::domain::{
    extract_embeddings_input_bytes, extract_prompt_text_bytes, measure_json_payload_text_bytes,
};
use crate::features::channels::UpstreamCandidate;
use crate::shared::error::now_ms;
use crate::shared::money::estimate_tokens_from_bytes;

#[derive(Debug, Clone)]
pub(super) enum UpstreamStreamError {
    #[allow(dead_code)]
    Interrupted(String),
    TimedOut,
}

pub(super) type BoxByteStream =
    Pin<Box<dyn Stream<Item = Result<Bytes, UpstreamStreamError>> + Send>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum UpstreamFailureKind {
    ClientRequestError,
    UpstreamNotFound,
    ProviderFailure,
}

#[derive(Debug, Clone)]
pub(super) struct UpstreamAttemptError {
    pub kind: UpstreamFailureKind,
    pub status_code: Option<u16>,
    pub retry_after_secs: Option<u64>,
    pub admin_summary: String,
    pub client_message: String,
}

impl UpstreamAttemptError {
    pub fn provider_failure(
        status_code: Option<u16>,
        retry_after_secs: Option<u64>,
        admin_summary: String,
    ) -> Self {
        Self {
            kind: UpstreamFailureKind::ProviderFailure,
            status_code,
            retry_after_secs,
            admin_summary,
            client_message: "All upstream providers failed to serve the request".to_string(),
        }
    }

    pub fn security_blocked(admin_summary: String) -> Self {
        Self {
            kind: UpstreamFailureKind::ProviderFailure,
            status_code: None,
            retry_after_secs: None,
            admin_summary,
            client_message: "Upstream target is blocked by gateway security policy".to_string(),
        }
    }

    pub fn timeout(admin_summary: String) -> Self {
        Self {
            kind: UpstreamFailureKind::ProviderFailure,
            status_code: None,
            retry_after_secs: None,
            admin_summary,
            client_message: "Upstream request timed out".to_string(),
        }
    }

    pub fn client_request_error(
        status_code: u16,
        retry_after_secs: Option<u64>,
        admin_summary: String,
    ) -> Self {
        Self {
            kind: UpstreamFailureKind::ClientRequestError,
            status_code: Some(status_code),
            retry_after_secs,
            client_message: admin_summary.clone(),
            admin_summary,
        }
    }

    pub fn upstream_not_found(retry_after_secs: Option<u64>, admin_summary: String) -> Self {
        Self {
            kind: UpstreamFailureKind::UpstreamNotFound,
            status_code: Some(404),
            retry_after_secs,
            client_message: admin_summary.clone(),
            admin_summary,
        }
    }
}

pub(super) enum UpstreamAttemptSuccess {
    NonStream {
        body: Bytes,
        ttft_ms: i64,
    },
    Stream {
        first_chunk: Bytes,
        rest: BoxByteStream,
        ttft_ms: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MockEndpoint {
    ChatCompletions { is_stream: bool },
    Responses { is_stream: bool },
    Embeddings,
    AnthropicMessages { is_stream: bool },
}

#[derive(Debug, Default)]
struct MockQueryOptions {
    ttft_ms: Option<u64>,
    chunk_delay_ms: Option<u64>,
    chunks: Option<usize>,
    retry_after_secs: Option<u64>,
    status: Option<u16>,
    reasoning: Option<bool>,
    prompt_tokens: Option<u64>,
    cached_tokens: Option<u64>,
    completion_tokens: Option<u64>,
}

fn parse_mock_query(parsed: &Url) -> MockQueryOptions {
    let mut opts = MockQueryOptions::default();
    for (k, v) in parsed.query_pairs() {
        match k.as_ref() {
            "ttft_ms" => opts.ttft_ms = v.parse::<u64>().ok(),
            "chunk_delay_ms" => opts.chunk_delay_ms = v.parse::<u64>().ok(),
            "chunks" => opts.chunks = v.parse::<usize>().ok(),
            "retry_after_secs" | "retry_after" => opts.retry_after_secs = v.parse::<u64>().ok(),
            "status" => opts.status = v.parse::<u16>().ok(),
            "reasoning" => {
                opts.reasoning = Some(matches!(
                    v.to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes"
                ));
            }
            "prompt_tokens" => opts.prompt_tokens = v.parse::<u64>().ok(),
            "cached_tokens" => opts.cached_tokens = v.parse::<u64>().ok(),
            "completion_tokens" => opts.completion_tokens = v.parse::<u64>().ok(),
            _ => {}
        }
    }
    opts
}

fn format_sse_data(value: &Value) -> Bytes {
    let mut buf = String::from("data: ");
    buf.push_str(&value.to_string());
    buf.push_str("\n\n");
    Bytes::from(buf)
}

fn format_sse_named_event(event_name: &str, value: &Value) -> Bytes {
    let mut buf = String::from("event: ");
    buf.push_str(event_name);
    buf.push_str("\ndata: ");
    buf.push_str(&value.to_string());
    buf.push_str("\n\n");
    Bytes::from(buf)
}

fn elapsed_ms(started: Instant) -> i64 {
    i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX)
}

pub(super) async fn execute_mock_candidate(
    dev_enabled: bool,
    candidate: &UpstreamCandidate,
    outbound_body: &[u8],
    endpoint: MockEndpoint,
) -> Result<UpstreamAttemptSuccess, UpstreamAttemptError> {
    if !dev_enabled {
        return Err(UpstreamAttemptError::security_blocked(
            "SSRF_BLOCKED: mock:// upstream scheme is forbidden outside --dev mode".to_string(),
        ));
    }

    let parsed = Url::parse(&candidate.base_url).map_err(|err| {
        UpstreamAttemptError::provider_failure(None, None, format!("invalid mock URL: {err}"))
    })?;

    let host = parsed.host_str().unwrap_or("default").to_ascii_lowercase();
    let query = parse_mock_query(&parsed);
    let timeout_dur = Duration::from_millis(
        u64::try_from(candidate.timeout_ms.clamp(1_000, 300_000)).unwrap_or(30_000),
    );
    let started = Instant::now();

    // 1. Key-secret deterministic fault injection (enables multi-key pool failover tests on one channel)
    let secret_lower = candidate.api_key.expose_secret().to_ascii_lowercase();
    if secret_lower.contains("fail429") {
        return Err(UpstreamAttemptError::provider_failure(
            Some(429),
            query.retry_after_secs,
            "mock key triggered simulated 429 rate limit".to_string(),
        ));
    }
    if secret_lower.contains("fail500") {
        return Err(UpstreamAttemptError::provider_failure(
            Some(500),
            None,
            "mock key triggered simulated 500 upstream error".to_string(),
        ));
    }
    if secret_lower.contains("fail502") {
        return Err(UpstreamAttemptError::provider_failure(
            Some(502),
            None,
            "mock key triggered simulated 502 bad gateway".to_string(),
        ));
    }
    if secret_lower.contains("failtimeout") {
        tokio::time::sleep(timeout_dur).await;
        return Err(UpstreamAttemptError::timeout(
            "mock key triggered simulated TTFT timeout".to_string(),
        ));
    }

    // 2. Host-level pre-TTFT error profiles
    match host.as_str() {
        "rate-limit" | "error-429" => {
            return Err(UpstreamAttemptError::provider_failure(
                Some(429),
                query.retry_after_secs,
                "mock://rate-limit simulated 429 Too Many Requests".to_string(),
            ));
        }
        "error-500" => {
            let code = query.status.unwrap_or(500);
            return Err(UpstreamAttemptError::provider_failure(
                Some(code),
                None,
                format!("mock://error-500 simulated HTTP {code}"),
            ));
        }
        "error-502" => {
            let code = query.status.unwrap_or(502);
            return Err(UpstreamAttemptError::provider_failure(
                Some(code),
                None,
                format!("mock://error-502 simulated HTTP {code}"),
            ));
        }
        "default" | "deterministic" | "openai-sim" | "reasoning" | "slow" | "slow-stream"
        | "no-usage" | "drop-midstream" => {}
        other => {
            return Err(UpstreamAttemptError::provider_failure(
                Some(502),
                None,
                format!("unknown mock:// profile '{other}'"),
            ));
        }
    }

    // 3. Configurable TTFT delay bounded by candidate timeout_ms
    let ttft_sleep_ms = if host == "slow" {
        query.ttft_ms.unwrap_or(150)
    } else {
        query.ttft_ms.unwrap_or(0)
    };
    if ttft_sleep_ms > 0 {
        let sleep_fut = tokio::time::sleep(Duration::from_millis(ttft_sleep_ms));
        if tokio::time::timeout(timeout_dur, sleep_fut).await.is_err() {
            return Err(UpstreamAttemptError::timeout(format!(
                "mock:// pre-TTFT delay ({ttft_sleep_ms}ms) exceeded channel timeout"
            )));
        }
    }

    let req_json: Value = serde_json::from_slice(outbound_body).unwrap_or_else(|_| json!({}));
    let upstream_model = req_json
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(&candidate.upstream_model)
        .to_string();

    if endpoint == MockEndpoint::Embeddings {
        if host == "drop-midstream" {
            return Err(UpstreamAttemptError::provider_failure(
                Some(502),
                None,
                "mock://drop-midstream aborted embeddings response".to_string(),
            ));
        }

        let input_val = req_json.get("input").cloned().unwrap_or(Value::Null);
        let input_bytes = extract_embeddings_input_bytes(&input_val).unwrap_or(8);
        let item_count = match &input_val {
            Value::Array(arr) if arr.iter().all(|v| v.is_string() || v.is_array()) => {
                arr.len().max(1)
            }
            _ => 1,
        };
        let prompt_tokens = query
            .prompt_tokens
            .unwrap_or_else(|| estimate_tokens_from_bytes(input_bytes).max(1));

        let data: Vec<Value> = (0..item_count)
            .map(|idx| {
                let shift = (idx as f64) * 0.01;
                json!({
                    "object": "embedding",
                    "index": idx,
                    "embedding": [
                        0.125 + shift,
                        -0.25,
                        0.375,
                        -0.5,
                        0.625,
                        -0.75,
                        0.875,
                        -0.125 - shift
                    ]
                })
            })
            .collect();

        let mut resp_obj = json!({
            "object": "list",
            "data": data,
            "model": upstream_model,
        });
        if host != "no-usage"
            && let Some(map) = resp_obj.as_object_mut()
        {
            map.insert(
                "usage".to_string(),
                json!({
                    "prompt_tokens": prompt_tokens,
                    "total_tokens": prompt_tokens
                }),
            );
        }

        return Ok(UpstreamAttemptSuccess::NonStream {
            body: Bytes::from(resp_obj.to_string()),
            ttft_ms: elapsed_ms(started),
        });
    }

    if let MockEndpoint::Responses { is_stream } = endpoint {
        let mut resp_prompt_bytes = req_json
            .get("input")
            .map(measure_json_payload_text_bytes)
            .unwrap_or(8);
        if let Some(instr) = req_json.get("instructions") {
            resp_prompt_bytes =
                resp_prompt_bytes.saturating_add(measure_json_payload_text_bytes(instr));
        }
        let prompt_tokens = query
            .prompt_tokens
            .unwrap_or_else(|| estimate_tokens_from_bytes(resp_prompt_bytes).max(4));
        let cached_tokens = query.cached_tokens.unwrap_or(0).min(prompt_tokens);
        let model_lower = upstream_model.to_ascii_lowercase();
        let emit_reasoning = query.reasoning.unwrap_or_else(|| {
            host == "reasoning" || model_lower.contains("deepseek") || model_lower.contains("r1")
        });
        let resp_id = format!("resp_mock_{}", (now_ms() / 1_000).max(0));

        if !is_stream {
            if host == "drop-midstream" {
                return Err(UpstreamAttemptError::provider_failure(
                    Some(502),
                    None,
                    "mock://drop-midstream aborted responses call".to_string(),
                ));
            }
            let content_text = format!("Deterministic mock response from {upstream_model}.");
            let completion_tokens = query
                .completion_tokens
                .unwrap_or_else(|| estimate_tokens_from_bytes(content_text.len()).max(6));
            let mut output_items = Vec::new();
            if emit_reasoning {
                output_items.push(json!({
                    "type": "reasoning",
                    "summary": [{ "type": "summary_text", "text": "Reasoning summary." }]
                }));
            }
            output_items.push(json!({
                "type": "message",
                "role": "assistant",
                "content": [{ "type": "output_text", "text": content_text }]
            }));
            let mut obj = json!({
                "id": resp_id,
                "object": "response",
                "status": "completed",
                "model": upstream_model,
                "output": output_items,
            });
            if host != "no-usage"
                && let Some(m) = obj.as_object_mut()
            {
                m.insert(
                    "usage".to_string(),
                    json!({
                        "input_tokens": prompt_tokens,
                        "input_tokens_details": { "cached_tokens": cached_tokens },
                        "output_tokens": completion_tokens,
                        "total_tokens": prompt_tokens.saturating_add(completion_tokens)
                    }),
                );
            }
            return Ok(UpstreamAttemptSuccess::NonStream {
                body: Bytes::from(obj.to_string()),
                ttft_ms: elapsed_ms(started),
            });
        }

        let mut planned: VecDeque<Result<Bytes, UpstreamStreamError>> = VecDeque::new();
        planned.push_back(Ok(format_sse_named_event(
            "response.created",
            &json!({
                "type": "response.created",
                "response": { "id": resp_id, "status": "in_progress", "model": upstream_model }
            }),
        )));

        if host == "drop-midstream" {
            planned.push_back(Ok(format_sse_named_event(
                "response.output_text.delta",
                &json!({ "type": "response.output_text.delta", "delta": "Partial responses stream." }),
            )));
            planned.push_back(Err(UpstreamStreamError::Interrupted(
                "mock midstream connection reset".to_string(),
            )));
        } else {
            let mut emitted_bytes = 0_usize;
            if emit_reasoning {
                let r_txt = "Planning response... ";
                emitted_bytes += r_txt.len();
                planned.push_back(Ok(format_sse_named_event(
                    "response.reasoning_summary_text.delta",
                    &json!({ "type": "response.reasoning_summary_text.delta", "delta": r_txt }),
                )));
            }
            for piece in ["Pilot ", "Responses ", "ok."] {
                emitted_bytes += piece.len();
                planned.push_back(Ok(format_sse_named_event(
                    "response.output_text.delta",
                    &json!({ "type": "response.output_text.delta", "delta": piece }),
                )));
            }
            let completion_tokens = query
                .completion_tokens
                .unwrap_or_else(|| estimate_tokens_from_bytes(emitted_bytes).max(6));
            let completed_payload = if host == "no-usage" {
                json!({
                    "type": "response.completed",
                    "response": { "id": resp_id, "status": "completed", "model": upstream_model }
                })
            } else {
                json!({
                    "type": "response.completed",
                    "response": {
                        "id": resp_id,
                        "status": "completed",
                        "model": upstream_model,
                        "usage": {
                            "input_tokens": prompt_tokens,
                            "input_tokens_details": { "cached_tokens": cached_tokens },
                            "output_tokens": completion_tokens,
                            "total_tokens": prompt_tokens.saturating_add(completion_tokens)
                        }
                    }
                })
            };
            planned.push_back(Ok(format_sse_named_event(
                "response.completed",
                &completed_payload,
            )));
        }

        let first_chunk = match planned.pop_front() {
            Some(Ok(b)) => b,
            _ => Bytes::new(),
        };
        let per_chunk_delay_ms = query.chunk_delay_ms.unwrap_or(0);
        let rest = stream::unfold(planned, move |mut queue| async move {
            let next_item = queue.pop_front()?;
            if per_chunk_delay_ms > 0
                && tokio::time::timeout(
                    timeout_dur,
                    tokio::time::sleep(Duration::from_millis(per_chunk_delay_ms)),
                )
                .await
                .is_err()
            {
                return Some((Err(UpstreamStreamError::TimedOut), VecDeque::new()));
            }
            Some((next_item, queue))
        });
        return Ok(UpstreamAttemptSuccess::Stream {
            first_chunk,
            rest: Box::pin(rest),
            ttft_ms: elapsed_ms(started),
        });
    }

    if let MockEndpoint::AnthropicMessages { is_stream } = endpoint {
        let mut ant_prompt_bytes = req_json
            .get("messages")
            .map(measure_json_payload_text_bytes)
            .unwrap_or(8);
        if let Some(sys) = req_json.get("system") {
            ant_prompt_bytes =
                ant_prompt_bytes.saturating_add(measure_json_payload_text_bytes(sys));
        }
        let prompt_tokens = query
            .prompt_tokens
            .unwrap_or_else(|| estimate_tokens_from_bytes(ant_prompt_bytes).max(4));
        let cache_read = query.cached_tokens.unwrap_or(0).min(prompt_tokens);
        let uncached_input = prompt_tokens.saturating_sub(cache_read);
        let emit_reasoning = query.reasoning.unwrap_or(host == "reasoning");
        let msg_id = format!("msg_mock_{}", (now_ms() / 1_000).max(0));

        if !is_stream {
            if host == "drop-midstream" {
                return Err(UpstreamAttemptError::provider_failure(
                    Some(502),
                    None,
                    "mock://drop-midstream aborted anthropic message".to_string(),
                ));
            }
            let content_text = format!("Deterministic Anthropic reply from {upstream_model}.");
            let completion_tokens = query
                .completion_tokens
                .unwrap_or_else(|| estimate_tokens_from_bytes(content_text.len()).max(6));
            let mut blocks = Vec::new();
            if emit_reasoning {
                blocks.push(json!({
                    "type": "thinking",
                    "thinking": "Evaluating request via Anthropic mock."
                }));
            }
            blocks.push(json!({ "type": "text", "text": content_text }));
            let obj = json!({
                "id": msg_id,
                "type": "message",
                "role": "assistant",
                "model": upstream_model,
                "content": blocks,
                "stop_reason": "end_turn",
                "usage": {
                    "input_tokens": uncached_input,
                    "cache_creation_input_tokens": 0,
                    "cache_read_input_tokens": cache_read,
                    "output_tokens": completion_tokens
                }
            });
            return Ok(UpstreamAttemptSuccess::NonStream {
                body: Bytes::from(obj.to_string()),
                ttft_ms: elapsed_ms(started),
            });
        }

        let mut planned: VecDeque<Result<Bytes, UpstreamStreamError>> = VecDeque::new();
        planned.push_back(Ok(format_sse_named_event(
            "message_start",
            &json!({
                "type": "message_start",
                "message": {
                    "id": msg_id,
                    "type": "message",
                    "role": "assistant",
                    "model": upstream_model,
                    "content": [],
                    "usage": {
                        "input_tokens": uncached_input,
                        "cache_creation_input_tokens": 0,
                        "cache_read_input_tokens": cache_read,
                        "output_tokens": 0
                    }
                }
            }),
        )));

        if host == "drop-midstream" {
            planned.push_back(Ok(format_sse_named_event(
                "content_block_delta",
                &json!({
                    "type": "content_block_delta",
                    "index": 0,
                    "delta": { "type": "text_delta", "text": "Partial Anthropic stream before drop." }
                }),
            )));
            planned.push_back(Err(UpstreamStreamError::Interrupted(
                "mock anthropic midstream connection reset".to_string(),
            )));
        } else {
            let mut emitted_bytes = 0_usize;
            if emit_reasoning {
                let th = "Thinking carefully... ";
                emitted_bytes += th.len();
                planned.push_back(Ok(format_sse_named_event(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": 0,
                        "delta": { "type": "thinking_delta", "thinking": th }
                    }),
                )));
            }
            for piece in ["Claude ", "Gate ", "ready."] {
                emitted_bytes += piece.len();
                planned.push_back(Ok(format_sse_named_event(
                    "content_block_delta",
                    &json!({
                        "type": "content_block_delta",
                        "index": 1,
                        "delta": { "type": "text_delta", "text": piece }
                    }),
                )));
            }
            let completion_tokens = query
                .completion_tokens
                .unwrap_or_else(|| estimate_tokens_from_bytes(emitted_bytes).max(6));
            planned.push_back(Ok(format_sse_named_event(
                "message_delta",
                &json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "end_turn" },
                    "usage": { "output_tokens": completion_tokens }
                }),
            )));
            planned.push_back(Ok(format_sse_named_event(
                "message_stop",
                &json!({ "type": "message_stop" }),
            )));
        }

        let first_chunk = match planned.pop_front() {
            Some(Ok(b)) => b,
            _ => Bytes::new(),
        };
        let per_chunk_delay_ms = if host == "slow-stream" {
            query.chunk_delay_ms.unwrap_or(80)
        } else {
            query.chunk_delay_ms.unwrap_or(0)
        };
        let rest = stream::unfold(planned, move |mut queue| async move {
            let next_item = queue.pop_front()?;
            if per_chunk_delay_ms > 0
                && tokio::time::timeout(
                    timeout_dur,
                    tokio::time::sleep(Duration::from_millis(per_chunk_delay_ms)),
                )
                .await
                .is_err()
            {
                return Some((Err(UpstreamStreamError::TimedOut), VecDeque::new()));
            }
            Some((next_item, queue))
        });
        return Ok(UpstreamAttemptSuccess::Stream {
            first_chunk,
            rest: Box::pin(rest),
            ttft_ms: elapsed_ms(started),
        });
    }

    let is_stream = matches!(endpoint, MockEndpoint::ChatCompletions { is_stream: true });
    let include_usage = req_json
        .get("stream_options")
        .and_then(|so| so.get("include_usage"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let prompt_bytes = req_json
        .get("messages")
        .and_then(Value::as_array)
        .map(|m| extract_prompt_text_bytes(m))
        .unwrap_or(8);

    let model_lower = upstream_model.to_ascii_lowercase();
    let emit_reasoning = query.reasoning.unwrap_or_else(|| {
        host == "reasoning" || model_lower.contains("deepseek") || model_lower.contains("r1")
    });

    let created_sec = (now_ms() / 1_000).max(0);
    let completion_id = format!("chatcmpl_mock_{created_sec}");
    let prompt_tokens = query
        .prompt_tokens
        .unwrap_or_else(|| estimate_tokens_from_bytes(prompt_bytes).max(4));
    let cached_tokens_opt = query.cached_tokens.map(|ct| ct.min(prompt_tokens));

    if !is_stream {
        if host == "drop-midstream" {
            return Err(UpstreamAttemptError::provider_failure(
                Some(502),
                None,
                "mock://drop-midstream aborted response".to_string(),
            ));
        }

        let content_text = format!("Deterministic mock reply from {upstream_model}.");
        let reasoning_text = emit_reasoning
            .then(|| "Analyzing request constraints and verifying deterministic path.".to_string());
        let completion_tokens = query.completion_tokens.unwrap_or_else(|| {
            let total_bytes = content_text.len() + reasoning_text.as_deref().map_or(0, str::len);
            estimate_tokens_from_bytes(total_bytes).max(6)
        });

        let mut msg_obj = json!({
            "role": "assistant",
            "content": content_text,
        });
        if let Some(r_txt) = reasoning_text
            && let Some(map) = msg_obj.as_object_mut()
        {
            map.insert("reasoning_content".to_string(), Value::String(r_txt));
        }

        let mut resp_obj = json!({
            "id": completion_id,
            "object": "chat.completion",
            "created": created_sec,
            "model": upstream_model,
            "choices": [{
                "index": 0,
                "message": msg_obj,
                "finish_reason": "stop"
            }]
        });
        if host != "no-usage"
            && let Some(map) = resp_obj.as_object_mut()
        {
            let mut usage_obj = json!({
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion_tokens,
                "total_tokens": prompt_tokens.saturating_add(completion_tokens)
            });
            if let Some(ct) = cached_tokens_opt
                && let Some(u_map) = usage_obj.as_object_mut()
            {
                u_map.insert(
                    "prompt_tokens_details".to_string(),
                    json!({ "cached_tokens": ct }),
                );
            }
            map.insert("usage".to_string(), usage_obj);
        }

        let body = Bytes::from(resp_obj.to_string());
        return Ok(UpstreamAttemptSuccess::NonStream {
            body,
            ttft_ms: elapsed_ms(started),
        });
    }

    // 4. Streaming SSE assembly (lazy unfold stream so client Drop halts immediately)
    let mut planned_items: VecDeque<Result<Bytes, UpstreamStreamError>> = VecDeque::new();

    if host == "drop-midstream" {
        planned_items.push_back(Ok(format_sse_data(&json!({
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": created_sec,
            "model": upstream_model,
            "choices": [{
                "index": 0,
                "delta": { "role": "assistant", "content": "Partial " },
                "finish_reason": null
            }]
        }))));
        planned_items.push_back(Ok(format_sse_data(&json!({
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": created_sec,
            "model": upstream_model,
            "choices": [{
                "index": 0,
                "delta": { "content": "stream before drop." },
                "finish_reason": null
            }]
        }))));
        planned_items.push_back(Err(UpstreamStreamError::Interrupted(
            "mock midstream connection reset".to_string(),
        )));
    } else {
        // Role opening chunk
        planned_items.push_back(Ok(format_sse_data(&json!({
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": created_sec,
            "model": upstream_model,
            "choices": [{
                "index": 0,
                "delta": { "role": "assistant", "content": "" },
                "finish_reason": null
            }]
        }))));

        let mut total_emitted_bytes = 0_usize;
        if emit_reasoning {
            for r_piece in ["Thinking through context... ", "Formulating answer."] {
                total_emitted_bytes += r_piece.len();
                planned_items.push_back(Ok(format_sse_data(&json!({
                    "id": completion_id,
                    "object": "chat.completion.chunk",
                    "created": created_sec,
                    "model": upstream_model,
                    "choices": [{
                        "index": 0,
                        "delta": { "reasoning_content": r_piece },
                        "finish_reason": null
                    }]
                }))));
            }
        }

        let token_pieces: Vec<String> = if host == "slow-stream" {
            let count = query.chunks.unwrap_or(20).clamp(2, 200);
            (0..count).map(|idx| format!("word{idx} ")).collect()
        } else {
            vec![
                "Pilot ".to_string(),
                "Gate ".to_string(),
                format!("({upstream_model}) "),
                "ready.".to_string(),
            ]
        };

        for piece in &token_pieces {
            total_emitted_bytes += piece.len();
            planned_items.push_back(Ok(format_sse_data(&json!({
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created_sec,
                "model": upstream_model,
                "choices": [{
                    "index": 0,
                    "delta": { "content": piece },
                    "finish_reason": null
                }]
            }))));
        }

        planned_items.push_back(Ok(format_sse_data(&json!({
            "id": completion_id,
            "object": "chat.completion.chunk",
            "created": created_sec,
            "model": upstream_model,
            "choices": [{
                "index": 0,
                "delta": {},
                "finish_reason": "stop"
            }]
        }))));

        if include_usage && host != "no-usage" {
            let completion_tokens = query
                .completion_tokens
                .unwrap_or_else(|| estimate_tokens_from_bytes(total_emitted_bytes).max(6));
            let mut usage_obj = json!({
                "prompt_tokens": prompt_tokens,
                "completion_tokens": completion_tokens,
                "total_tokens": prompt_tokens.saturating_add(completion_tokens)
            });
            if let Some(ct) = cached_tokens_opt
                && let Some(u_map) = usage_obj.as_object_mut()
            {
                u_map.insert(
                    "prompt_tokens_details".to_string(),
                    json!({ "cached_tokens": ct }),
                );
            }
            planned_items.push_back(Ok(format_sse_data(&json!({
                "id": completion_id,
                "object": "chat.completion.chunk",
                "created": created_sec,
                "model": upstream_model,
                "choices": [],
                "usage": usage_obj
            }))));
        }

        planned_items.push_back(Ok(Bytes::from_static(b"data: [DONE]\n\n")));
    }

    let first_chunk = match planned_items.pop_front() {
        Some(Ok(bytes)) => bytes,
        Some(Err(_)) | None => Bytes::from_static(b"data: [DONE]\n\n"),
    };
    let ttft_ms = elapsed_ms(started);

    let per_chunk_delay_ms = if host == "slow-stream" {
        query.chunk_delay_ms.unwrap_or(80)
    } else {
        query.chunk_delay_ms.unwrap_or(0)
    };

    let rest = stream::unfold(planned_items, move |mut queue| async move {
        let next_item = queue.pop_front()?;
        if per_chunk_delay_ms > 0
            && tokio::time::timeout(
                timeout_dur,
                tokio::time::sleep(Duration::from_millis(per_chunk_delay_ms)),
            )
            .await
            .is_err()
        {
            return Some((Err(UpstreamStreamError::TimedOut), VecDeque::new()));
        }
        Some((next_item, queue))
    });

    Ok(UpstreamAttemptSuccess::Stream {
        first_chunk,
        rest: Box::pin(rest),
        ttft_ms,
    })
}
