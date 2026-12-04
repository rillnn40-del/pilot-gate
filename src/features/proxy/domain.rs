//! Pure domain models, OpenAI request/SSE parsers, and payload rewriters for `/v1/*`.

use axum::http::{HeaderMap, header};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::shared::error::OpenAiError;

pub(super) const MAX_CHAT_REQUEST_BYTES: usize = 8 * 1024 * 1024;
pub(super) const MAX_NON_STREAM_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
const MAX_MODEL_NAME_CHARS: usize = 128;
const MAX_SSE_LINE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone)]
pub(super) struct ParsedChatRequest {
    pub logical_model: String,
    pub is_stream: bool,
    pub prompt_bytes: usize,
    pub preflight_input_bytes: usize,
    pub raw_body: Map<String, Value>,
}

#[derive(Debug, Clone)]
pub(super) struct ParsedEmbeddingsRequest {
    pub logical_model: String,
    pub prompt_bytes: usize,
    pub preflight_input_bytes: usize,
    pub raw_body: Map<String, Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct ExactTokenUsage {
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub completion_tokens: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SseFrameDelta {
    pub content: Option<String>,
    pub reasoning: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct ParsedNonStreamCompletion {
    pub exact_usage: Option<ExactTokenUsage>,
    pub completion_bytes: usize,
    pub content: Option<String>,
    pub reasoning: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct PromptTokensDetailsProbe {
    #[serde(default)]
    cached_tokens: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct SseUsageProbe {
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetailsProbe>,
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u64>,
    #[serde(default)]
    cache_read_input_tokens: Option<u64>,
}

impl SseUsageProbe {
    fn into_exact_usage(self) -> ExactTokenUsage {
        let raw_cached = self
            .prompt_tokens_details
            .and_then(|d| d.cached_tokens)
            .or(self.prompt_cache_hit_tokens)
            .or(self.cache_read_input_tokens)
            .unwrap_or(0);
        ExactTokenUsage {
            prompt_tokens: self.prompt_tokens,
            cached_tokens: raw_cached.min(self.prompt_tokens),
            completion_tokens: self.completion_tokens,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct ToolCallFunctionProbe {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct ToolCallProbe {
    #[serde(default)]
    function: Option<ToolCallFunctionProbe>,
}

fn count_tool_calls_bytes(tool_calls: &[ToolCallProbe]) -> usize {
    let mut total = 0_usize;
    for tc in tool_calls {
        if let Some(fn_obj) = &tc.function {
            if let Some(name) = &fn_obj.name {
                total = total.saturating_add(name.len());
            }
            if let Some(args) = &fn_obj.arguments {
                total = total.saturating_add(args.len());
            }
        }
    }
    total
}

#[derive(Debug, Default, Deserialize)]
struct SseDeltaProbe {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ToolCallProbe>,
}

#[derive(Debug, Default, Deserialize)]
struct SseChoiceProbe {
    #[serde(default)]
    delta: SseDeltaProbe,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SseChunkProbe {
    #[serde(default)]
    choices: Vec<SseChoiceProbe>,
    #[serde(default)]
    usage: Option<SseUsageProbe>,
}

#[derive(Debug, Default, Deserialize)]
struct NonStreamMessageProbe {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
    #[serde(default)]
    tool_calls: Vec<ToolCallProbe>,
}

#[derive(Debug, Default, Deserialize)]
struct NonStreamChoiceProbe {
    #[serde(default)]
    message: Option<NonStreamMessageProbe>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct NonStreamCompletionProbe {
    #[serde(default)]
    choices: Vec<NonStreamChoiceProbe>,
    #[serde(default)]
    usage: Option<SseUsageProbe>,
}

#[derive(Debug, Default)]
pub(super) struct SseUsageAccumulator {
    line_buf: Vec<u8>,
    line_overflowed: bool,
    exact_usage: Option<ExactTokenUsage>,
    emitted_completion_bytes: usize,
}

impl SseUsageAccumulator {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn feed_bytes(&mut self, chunk: &[u8]) -> Vec<SseFrameDelta> {
        let mut deltas = Vec::new();
        for segment in chunk.split_inclusive(|&b| b == b'\n') {
            let ends_with_nl = segment.ends_with(b"\n");
            let payload_slice = if ends_with_nl {
                &segment[..segment.len() - 1]
            } else {
                segment
            };

            if !self.line_overflowed {
                let remaining = MAX_SSE_LINE_BYTES.saturating_sub(self.line_buf.len());
                if payload_slice.len() <= remaining {
                    self.line_buf.extend_from_slice(payload_slice);
                } else {
                    self.line_buf.clear();
                    self.line_overflowed = true;
                }
            }

            if ends_with_nl {
                if !self.line_overflowed
                    && !self.line_buf.is_empty()
                    && let Some(delta) = self.process_complete_line()
                {
                    deltas.push(delta);
                }
                self.line_buf.clear();
                self.line_overflowed = false;
            }
        }
        deltas
    }

    pub(super) fn finish(&mut self) -> Vec<SseFrameDelta> {
        let mut deltas = Vec::new();
        if !self.line_overflowed
            && !self.line_buf.is_empty()
            && let Some(delta) = self.process_complete_line()
        {
            deltas.push(delta);
        }
        self.line_buf.clear();
        self.line_overflowed = false;
        deltas
    }

    fn process_complete_line(&mut self) -> Option<SseFrameDelta> {
        let mut slice = self.line_buf.as_slice();
        if let Some(stripped) = slice.strip_suffix(b"\r") {
            slice = stripped;
        }
        let line = std::str::from_utf8(slice).ok()?;
        let data_part = line.strip_prefix("data:")?.trim();
        if data_part.is_empty() || data_part == "[DONE]" {
            return None;
        }

        let probe: SseChunkProbe = serde_json::from_str(data_part).ok()?;
        if let Some(usage) = probe.usage {
            self.exact_usage = Some(usage.into_exact_usage());
        }

        let mut content_acc = String::new();
        let mut reasoning_acc = String::new();

        for choice in probe.choices {
            if let Some(c) = choice.delta.content
                && !c.is_empty()
            {
                self.emitted_completion_bytes =
                    self.emitted_completion_bytes.saturating_add(c.len());
                content_acc.push_str(&c);
            } else if let Some(t) = choice.text
                && !t.is_empty()
            {
                self.emitted_completion_bytes =
                    self.emitted_completion_bytes.saturating_add(t.len());
                content_acc.push_str(&t);
            }

            let maybe_reasoning = choice.delta.reasoning_content.or(choice.delta.reasoning);
            if let Some(r) = maybe_reasoning
                && !r.is_empty()
            {
                self.emitted_completion_bytes =
                    self.emitted_completion_bytes.saturating_add(r.len());
                reasoning_acc.push_str(&r);
            }

            if !choice.delta.tool_calls.is_empty() {
                self.emitted_completion_bytes = self
                    .emitted_completion_bytes
                    .saturating_add(count_tool_calls_bytes(&choice.delta.tool_calls));
            }
        }

        if content_acc.is_empty() && reasoning_acc.is_empty() {
            None
        } else {
            Some(SseFrameDelta {
                content: (!content_acc.is_empty()).then_some(content_acc),
                reasoning: (!reasoning_acc.is_empty()).then_some(reasoning_acc),
            })
        }
    }

    pub(super) fn exact_usage(&self) -> Option<ExactTokenUsage> {
        self.exact_usage
    }

    pub(super) fn emitted_completion_bytes(&self) -> usize {
        self.emitted_completion_bytes
    }
}

/// Strictly extracts `Authorization: Bearer <token>` on `/v1/*`, ignoring all cookies.
pub(super) fn extract_bearer_token(headers: &HeaderMap) -> Result<&str, OpenAiError> {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            OpenAiError::invalid_api_key("Missing Authorization: Bearer <api_key> header")
        })?;

    let Some((scheme, rest)) = raw.split_once(char::is_whitespace) else {
        return Err(OpenAiError::invalid_api_key(
            "Malformed Authorization header; expected Bearer <api_key>",
        ));
    };
    if !scheme.eq_ignore_ascii_case("bearer") {
        return Err(OpenAiError::invalid_api_key(
            "Unsupported Authorization scheme; expected Bearer <api_key>",
        ));
    }

    let token = rest.trim();
    if token.is_empty() {
        return Err(OpenAiError::invalid_api_key("Bearer API key is empty"));
    }
    Ok(token)
}

pub(super) fn measure_json_payload_text_bytes(val: &Value) -> usize {
    let mut total = 0_usize;
    let mut stack = Vec::with_capacity(16);
    stack.push(val);
    while let Some(node) = stack.pop() {
        match node {
            Value::String(s) => {
                total = total.saturating_add(s.len());
            }
            Value::Array(arr) => {
                for item in arr {
                    stack.push(item);
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    if k != "model" && k != "role" && k != "type" {
                        total = total.saturating_add(k.len());
                    }
                    stack.push(v);
                }
            }
            _ => {}
        }
    }
    total
}

pub(super) fn measure_json_map_text_bytes(map: &Map<String, Value>) -> usize {
    let mut total = 0_usize;
    for (k, v) in map {
        if k == "model" {
            continue;
        }
        if k != "role" && k != "type" {
            total = total.saturating_add(k.len());
        }
        total = total.saturating_add(measure_json_payload_text_bytes(v));
    }
    total
}

pub(super) fn extract_prompt_text_bytes(messages: &[Value]) -> usize {
    let mut text_bytes = 0_usize;
    for msg in messages {
        if let Some(content) = msg.get("content") {
            match content {
                Value::String(s) => {
                    text_bytes = text_bytes.saturating_add(s.len());
                }
                Value::Array(parts) => {
                    for part in parts {
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            text_bytes = text_bytes.saturating_add(t.len());
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(tool_calls) = msg.get("tool_calls").and_then(Value::as_array) {
            for tc in tool_calls {
                if let Some(args) = tc
                    .get("function")
                    .and_then(|f| f.get("arguments"))
                    .and_then(Value::as_str)
                {
                    text_bytes = text_bytes.saturating_add(args.len());
                }
            }
        }
    }

    if text_bytes > 0 {
        text_bytes
    } else if messages.is_empty() {
        0
    } else {
        serde_json::to_vec(messages)
            .map(|v| v.len().max(1))
            .unwrap_or(1)
    }
}

pub(super) fn parse_chat_completions_request(
    bytes: &[u8],
) -> Result<ParsedChatRequest, OpenAiError> {
    if bytes.is_empty() {
        return Err(OpenAiError::bad_request("Request body must not be empty"));
    }
    if bytes.len() > MAX_CHAT_REQUEST_BYTES {
        return Err(OpenAiError::bad_request(
            "Request body exceeds maximum allowed size (8 MiB)",
        ));
    }

    let root: Value = serde_json::from_slice(bytes)
        .map_err(|err| OpenAiError::bad_request(format!("Malformed JSON request body: {err}")))?;

    let Value::Object(raw_body) = root else {
        return Err(OpenAiError::bad_request(
            "Request body must be a JSON object",
        ));
    };

    let logical_model = raw_body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| {
            !m.is_empty()
                && m.chars().count() <= MAX_MODEL_NAME_CHARS
                && !m.chars().any(char::is_control)
        })
        .ok_or_else(|| {
            OpenAiError::bad_request("Field 'model' is required and must be a valid string")
        })?
        .to_string();

    let messages = raw_body
        .get("messages")
        .and_then(Value::as_array)
        .filter(|arr| !arr.is_empty())
        .ok_or_else(|| OpenAiError::bad_request("Field 'messages' must be a non-empty array"))?;

    let is_stream = match raw_body.get("stream") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(_) => {
            return Err(OpenAiError::bad_request("Field 'stream' must be a boolean"));
        }
    };

    let prompt_bytes = extract_prompt_text_bytes(messages);
    let preflight_input_bytes = prompt_bytes
        .max(measure_json_map_text_bytes(&raw_body))
        .max(bytes.len() / 2);

    Ok(ParsedChatRequest {
        logical_model,
        is_stream,
        prompt_bytes,
        preflight_input_bytes,
        raw_body,
    })
}

pub(super) fn build_upstream_payload(
    raw_body: &Map<String, Value>,
    upstream_model: &str,
    is_stream: bool,
    inject_include_usage: bool,
) -> Result<Vec<u8>, OpenAiError> {
    let mut outbound = raw_body.clone();
    outbound.insert(
        "model".to_string(),
        Value::String(upstream_model.to_string()),
    );

    if is_stream {
        outbound.insert("stream".to_string(), Value::Bool(true));
        if inject_include_usage {
            match outbound.get_mut("stream_options") {
                Some(Value::Object(opts)) => {
                    opts.insert("include_usage".to_string(), Value::Bool(true));
                }
                _ => {
                    outbound.insert(
                        "stream_options".to_string(),
                        json!({ "include_usage": true }),
                    );
                }
            }
        }
    }

    serde_json::to_vec(&Value::Object(outbound))
        .map_err(|_| OpenAiError::internal("Failed to serialize upstream request payload"))
}

pub(super) fn parse_embeddings_request(
    bytes: &[u8],
) -> Result<ParsedEmbeddingsRequest, OpenAiError> {
    if bytes.is_empty() {
        return Err(OpenAiError::bad_request("Request body must not be empty"));
    }
    if bytes.len() > MAX_CHAT_REQUEST_BYTES {
        return Err(OpenAiError::bad_request(
            "Request body exceeds maximum allowed size (8 MiB)",
        ));
    }

    let root: Value = serde_json::from_slice(bytes)
        .map_err(|err| OpenAiError::bad_request(format!("Malformed JSON request body: {err}")))?;

    let Value::Object(raw_body) = root else {
        return Err(OpenAiError::bad_request(
            "Request body must be a JSON object",
        ));
    };

    let logical_model = raw_body
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| {
            !m.is_empty()
                && m.chars().count() <= MAX_MODEL_NAME_CHARS
                && !m.chars().any(char::is_control)
        })
        .ok_or_else(|| {
            OpenAiError::bad_request("Field 'model' is required and must be a valid string")
        })?
        .to_string();

    let Some(input_val) = raw_body.get("input") else {
        return Err(OpenAiError::bad_request("Field 'input' is required"));
    };

    let prompt_bytes = extract_embeddings_input_bytes(input_val)?;
    let preflight_input_bytes = prompt_bytes
        .max(measure_json_map_text_bytes(&raw_body))
        .max(bytes.len() / 2);

    Ok(ParsedEmbeddingsRequest {
        logical_model,
        prompt_bytes,
        preflight_input_bytes,
        raw_body,
    })
}

pub(super) fn extract_embeddings_input_bytes(input_val: &Value) -> Result<usize, OpenAiError> {
    match input_val {
        Value::String(s) => {
            if s.is_empty() {
                return Err(OpenAiError::bad_request(
                    "Field 'input' string must not be empty",
                ));
            }
            Ok(s.len())
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                return Err(OpenAiError::bad_request(
                    "Field 'input' array must not be empty",
                ));
            }
            if arr.iter().all(Value::is_string) {
                let mut total = 0_usize;
                for item in arr {
                    let Some(s) = item.as_str().filter(|s| !s.is_empty()) else {
                        return Err(OpenAiError::bad_request(
                            "Field 'input' string array must not contain empty strings",
                        ));
                    };
                    total = total.saturating_add(s.len());
                }
                return Ok(total);
            }
            if arr.iter().all(|v| v.as_u64().is_some()) {
                return Ok(arr.len().saturating_mul(4));
            }
            if arr.iter().all(Value::is_array) {
                let mut total_toks = 0_usize;
                for sub in arr {
                    let Some(tokens) = sub.as_array().filter(|t| !t.is_empty()) else {
                        return Err(OpenAiError::bad_request(
                            "Field 'input' token batch must not contain empty arrays",
                        ));
                    };
                    if !tokens.iter().all(|v| v.as_u64().is_some()) {
                        return Err(OpenAiError::bad_request(
                            "Field 'input' token arrays must contain non-negative integers",
                        ));
                    }
                    total_toks = total_toks.saturating_add(tokens.len());
                }
                return Ok(total_toks.saturating_mul(4));
            }
            Err(OpenAiError::bad_request(
                "Field 'input' must be a non-empty string, string array, or token integer array",
            ))
        }
        _ => Err(OpenAiError::bad_request(
            "Field 'input' must be a non-empty string, string array, or token integer array",
        )),
    }
}

pub(super) fn build_embeddings_upstream_payload(
    raw_body: &Map<String, Value>,
    upstream_model: &str,
) -> Result<Vec<u8>, OpenAiError> {
    let mut outbound = raw_body.clone();
    outbound.insert(
        "model".to_string(),
        Value::String(upstream_model.to_string()),
    );
    serde_json::to_vec(&Value::Object(outbound))
        .map_err(|_| OpenAiError::internal("Failed to serialize upstream embeddings payload"))
}

#[derive(Debug, Default, Deserialize)]
struct EmbeddingsResponseProbe {
    #[serde(default)]
    usage: Option<SseUsageProbe>,
}

pub(super) fn extract_embeddings_usage(body: &[u8]) -> Option<ExactTokenUsage> {
    let probe: EmbeddingsResponseProbe = serde_json::from_slice(body).ok()?;
    probe.usage.map(|u| {
        let mut exact = u.into_exact_usage();
        exact.completion_tokens = 0;
        exact
    })
}

pub(super) fn extract_non_stream_usage_and_deltas(body: &[u8]) -> ParsedNonStreamCompletion {
    let Ok(probe) = serde_json::from_slice::<NonStreamCompletionProbe>(body) else {
        return ParsedNonStreamCompletion::default();
    };

    let exact_usage = probe.usage.map(SseUsageProbe::into_exact_usage);
    let mut completion_bytes = 0_usize;
    let mut content_acc = String::new();
    let mut reasoning_acc = String::new();

    for choice in probe.choices {
        if let Some(msg) = choice.message {
            if let Some(c) = msg.content
                && !c.is_empty()
            {
                completion_bytes = completion_bytes.saturating_add(c.len());
                content_acc.push_str(&c);
            }
            if let Some(r) = msg.reasoning_content.or(msg.reasoning)
                && !r.is_empty()
            {
                completion_bytes = completion_bytes.saturating_add(r.len());
                reasoning_acc.push_str(&r);
            }
            if !msg.tool_calls.is_empty() {
                completion_bytes =
                    completion_bytes.saturating_add(count_tool_calls_bytes(&msg.tool_calls));
            }
        } else if let Some(t) = choice.text
            && !t.is_empty()
        {
            completion_bytes = completion_bytes.saturating_add(t.len());
            content_acc.push_str(&t);
        }
    }

    ParsedNonStreamCompletion {
        exact_usage,
        completion_bytes,
        content: (!content_acc.is_empty()).then_some(content_acc),
        reasoning: (!reasoning_acc.is_empty()).then_some(reasoning_acc),
    }
}

/// Pure throughput display metric (`tokens/s` rounded to 1 decimal place; NEVER used for billing).
pub(super) fn compute_tps(completion_tokens: u64, duration_ms: i64) -> f64 {
    if completion_tokens == 0 {
        return 0.0;
    }
    let effective_ms = duration_ms.max(1) as f64;
    let raw_tps = (completion_tokens as f64) * 1_000.0 / effective_ms;
    (raw_tps * 10.0).round() / 10.0
}

/// Redacts active secrets, provider key formats, Bearer tokens, and internal URLs from upstream
/// error strings so provider error payloads can never leak credentials or topology.
pub(super) fn redact_upstream_error_with_secret(raw: &str, active_secret: Option<&str>) -> String {
    crate::shared::crypto::redact_sensitive_text(raw, active_secret, 240)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use axum::http::{HeaderValue, StatusCode, header};
    use serde_json::json;

    use super::*;

    #[test]
    fn bearer_extractor_accepts_only_valid_bearer_header_and_ignores_cookies() {
        let mut cookie_only = HeaderMap::new();
        cookie_only.insert(
            header::COOKIE,
            HeaderValue::from_static("pilot_session=valid_cookie_token"),
        );
        let err = extract_bearer_token(&cookie_only).unwrap_err();
        assert_eq!(err.status, StatusCode::UNAUTHORIZED);
        assert_eq!(err.code, "invalid_api_key");

        let mut basic_auth = HeaderMap::new();
        basic_auth.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("Basic dXNlcjpwYXNz"),
        );
        assert_eq!(
            extract_bearer_token(&basic_auth).unwrap_err().code,
            "invalid_api_key"
        );

        let mut valid = HeaderMap::new();
        valid.insert(
            header::AUTHORIZATION,
            HeaderValue::from_static("bearer   sk-pilot-abcdef1234567890  "),
        );
        assert_eq!(
            extract_bearer_token(&valid).unwrap(),
            "sk-pilot-abcdef1234567890"
        );
    }

    #[test]
    fn rewrites_upstream_model_and_injects_include_usage_only_when_streaming() {
        let req_bytes = serde_json::to_vec(&json!({
            "model": "gpt-4o",
            "messages": [{"role": "user", "content": "Hello world!"}],
            "stream": true,
            "stream_options": {"include_usage": false, "custom_flag": true}
        }))
        .unwrap();

        let parsed = parse_chat_completions_request(&req_bytes).unwrap();
        assert_eq!(parsed.logical_model, "gpt-4o");
        assert!(parsed.is_stream);
        assert_eq!(parsed.prompt_bytes, 12);

        let rewritten_bytes =
            build_upstream_payload(&parsed.raw_body, "gpt-4o-2024-11-20", true, true).unwrap();
        let rewritten: Value = serde_json::from_slice(&rewritten_bytes).unwrap();
        assert_eq!(rewritten["model"], "gpt-4o-2024-11-20");
        assert_eq!(rewritten["stream_options"]["include_usage"], true);
        assert_eq!(rewritten["stream_options"]["custom_flag"], true);

        // When inject_include_usage is false, stream_options is left untouched (or absent)
        let strict_req_bytes = serde_json::to_vec(&json!({
            "model": "gpt-4o",
            "messages": [{"role": "user", "content": "Hello world!"}],
            "stream": true
        }))
        .unwrap();
        let parsed_strict = parse_chat_completions_request(&strict_req_bytes).unwrap();
        let strict_out_bytes =
            build_upstream_payload(&parsed_strict.raw_body, "gpt-4o-strict", true, false).unwrap();
        let strict_out: Value = serde_json::from_slice(&strict_out_bytes).unwrap();
        assert_eq!(strict_out["model"], "gpt-4o-strict");
        assert!(strict_out.get("stream_options").is_none());

        // Non-streaming must NOT inject stream_options
        let non_stream_req = serde_json::to_vec(&json!({
            "model": "gpt-4o-mini",
            "messages": [{"role": "user", "content": "Hi"}]
        }))
        .unwrap();
        let parsed_ns = parse_chat_completions_request(&non_stream_req).unwrap();
        assert!(!parsed_ns.is_stream);
        let ns_bytes =
            build_upstream_payload(&parsed_ns.raw_body, "gpt-4o-mini-upstream", false, true)
                .unwrap();
        let ns_val: Value = serde_json::from_slice(&ns_bytes).unwrap();
        assert_eq!(ns_val["model"], "gpt-4o-mini-upstream");
        assert!(ns_val.get("stream_options").is_none());
    }

    #[test]
    fn sse_accumulator_handles_split_utf8_chunks_reasoning_and_tail_usage() {
        let mut acc = SseUsageAccumulator::new();

        let frame1 = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"先思考\"}}]}\n\n";
        let frame2 = "data: {\"choices\":[{\"delta\":{\"content\":\"你好世界\"}}]}\n\n";
        let frame3 = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":19,\"completion_tokens\":7,\"total_tokens\":26}}\n\ndata: [DONE]\n\n";
        let combined = format!("{frame1}{frame2}{frame3}");
        let raw = combined.as_bytes();

        // Feed 3 bytes at a time to stress UTF-8 multi-byte boundaries and CR/LF splits
        let mut deltas = Vec::new();
        for b in raw.chunks(3) {
            deltas.extend(acc.feed_bytes(b));
        }
        deltas.extend(acc.finish());

        assert_eq!(
            deltas,
            vec![
                SseFrameDelta {
                    content: None,
                    reasoning: Some("先思考".to_string()),
                },
                SseFrameDelta {
                    content: Some("你好世界".to_string()),
                    reasoning: None,
                },
            ]
        );
        assert_eq!(
            acc.emitted_completion_bytes(),
            "先思考".len() + "你好世界".len()
        );
        assert_eq!(
            acc.exact_usage(),
            Some(ExactTokenUsage {
                prompt_tokens: 19,
                cached_tokens: 0,
                completion_tokens: 7,
            })
        );

        // Verify OpenAI / DeepSeek / Aggregator cache token field extraction & clamping
        let ds_body = serde_json::to_vec(&json!({
            "choices": [],
            "usage": { "prompt_tokens": 50, "prompt_cache_hit_tokens": 35, "completion_tokens": 10 }
        }))
        .unwrap();
        assert_eq!(
            extract_non_stream_usage_and_deltas(&ds_body).exact_usage,
            Some(ExactTokenUsage {
                prompt_tokens: 50,
                cached_tokens: 35,
                completion_tokens: 10,
            })
        );

        let agg_body = serde_json::to_vec(&json!({
            "choices": [],
            "usage": { "prompt_tokens": 20, "cache_read_input_tokens": 99, "completion_tokens": 5 }
        }))
        .unwrap();
        assert_eq!(
            extract_non_stream_usage_and_deltas(&agg_body).exact_usage,
            Some(ExactTokenUsage {
                prompt_tokens: 20,
                cached_tokens: 20, // clamped to <= prompt_tokens
                completion_tokens: 5,
            })
        );
    }

    #[test]
    fn redact_upstream_error_with_secret_scrubs_non_sk_keys_bearer_hex_and_urls() {
        let raw = "Upstream http://10.0.0.5:8080/v1/chat/completions failed: active=MyCustomKey+77/88, gcp=AIzaSyTestSecret99887766, azure=a1b2c3d4e5f60123456789abcdef0123, auth Bearer custom_tok_123";
        let redacted = redact_upstream_error_with_secret(raw, Some("MyCustomKey+77/88"));
        assert!(!redacted.contains("MyCustomKey"));
        assert!(!redacted.contains("AIzaSyTestSecret99887766"));
        assert!(!redacted.contains("a1b2c3d4e5f60123456789abcdef0123"));
        assert!(!redacted.contains("custom_tok_123"));
        assert!(!redacted.contains("10.0.0.5"));

        let encoded = "Query failed with MyCustomKey%2B77%2F88 in upstream";
        let redacted_enc = redact_upstream_error_with_secret(encoded, Some("MyCustomKey+77/88"));
        assert!(!redacted_enc.contains("MyCustomKey"));
    }

    #[test]
    fn sse_and_non_stream_accumulators_account_for_tool_call_name_and_argument_bytes() {
        let mut acc = SseUsageAccumulator::new();
        let tool_sse = "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"name\":\"search_docs\",\"arguments\":\"{\\\"q\\\":\\\"sqlite\\\"}\"}}]}}]}\n\ndata: [DONE]\n\n";
        acc.feed_bytes(tool_sse.as_bytes());
        acc.finish();
        assert_eq!(
            acc.emitted_completion_bytes(),
            "search_docs".len() + "{\"q\":\"sqlite\"}".len()
        );

        let ns_body = serde_json::to_vec(&json!({
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_1",
                        "type": "function",
                        "function": { "name": "get_weather", "arguments": "{\"city\":\"Tokyo\"}" }
                    }]
                }
            }]
        }))
        .unwrap();
        let parsed = extract_non_stream_usage_and_deltas(&ns_body);
        assert_eq!(
            parsed.completion_bytes,
            "get_weather".len() + "{\"city\":\"Tokyo\"}".len()
        );
    }

    #[test]
    fn measure_json_payload_text_bytes_counts_deep_nested_strings_without_recursion() {
        let nested = json!({
            "model": "gpt-4o",
            "messages": [
                {
                    "role": "user",
                    "content": [
                        { "type": "input_text", "text": "alpha" },
                        { "type": "tool_result", "output": { "nested": ["bravo", "charlie"] } }
                    ]
                }
            ],
            "tools": [
                { "name": "lookup", "description": "delta_tool_description_payload" }
            ]
        });
        let bytes_counted = measure_json_payload_text_bytes(&nested);
        assert!(
            bytes_counted
                >= "alpha".len()
                    + "bravo".len()
                    + "charlie".len()
                    + "delta_tool_description_payload".len(),
            "expected deep string bytes counted, got {bytes_counted}"
        );
    }
}
