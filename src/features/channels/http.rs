//! Axum HTTP DTOs and handlers for `/admin/channels*` and `/admin/pricings*`.
//!
//! All endpoints require `AdminUser` (which enforces session authentication, RBAC `admin` role,
//! `Origin == Host` same-origin check, and constant-time `X-CSRF-Token` validation on writes).

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::rejection::BytesRejection;
use axum::extract::{Path, State};
use axum::http::{Extensions, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use bytes::Bytes;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::domain::{
    ChannelProtocol, build_anthropic_endpoint_url, normalize_model_map, validate_channel_name,
    validate_key_label, validate_model_id, validate_pricing_values, validate_priority,
    validate_timeout_ms, validate_weight,
};
use super::repo::{
    self, ChannelDto, ChannelKeyDto, CreateChannelParams, ModelPricingDto, PreparedNewKey,
    UpdateChannelKeyParams, UpdateChannelParams,
};
use crate::app::AppState;
use crate::features::auth::AdminUser;
use crate::shared::crypto;
use crate::shared::error::{ApiError, ApiJson, extract_request_id, now_ms};
use crate::shared::ssrf;

const DEFAULT_TIMEOUT_MS: i64 = 30_000;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListChannelsResponse {
    server_now_ms: i64,
    channels: Vec<ChannelDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SingleChannelResponse {
    server_now_ms: i64,
    channel: ChannelDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SingleChannelKeyResponse {
    server_now_ms: i64,
    key: ChannelKeyDto,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ListPricingsResponse {
    server_now_ms: i64,
    pricings: Vec<ModelPricingDto>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SinglePricingResponse {
    server_now_ms: i64,
    pricing: ModelPricingDto,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InitialChannelKeyInput {
    #[serde(default)]
    label: String,
    secret: String,
}

impl std::fmt::Debug for InitialChannelKeyInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InitialChannelKeyInput")
            .field("label", &self.label)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateChannelRequest {
    name: String,
    base_url: String,
    #[serde(default)]
    upstream_protocol: Option<ChannelProtocol>,
    #[serde(default)]
    use_outbound_proxy: Option<bool>,
    priority: i64,
    weight: i64,
    enabled: Option<bool>,
    #[serde(default)]
    inject_include_usage: Option<bool>,
    #[serde(default)]
    model_map: BTreeMap<String, String>,
    timeout_ms: Option<i64>,
    #[serde(default)]
    initial_keys: Vec<InitialChannelKeyInput>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateChannelRequest {
    expected_version: i64,
    name: Option<String>,
    base_url: Option<String>,
    #[serde(default)]
    upstream_protocol: Option<ChannelProtocol>,
    #[serde(default)]
    use_outbound_proxy: Option<bool>,
    priority: Option<i64>,
    weight: Option<i64>,
    enabled: Option<bool>,
    #[serde(default)]
    inject_include_usage: Option<bool>,
    model_map: Option<BTreeMap<String, String>>,
    timeout_ms: Option<i64>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddChannelKeyRequest {
    #[serde(default)]
    label: String,
    secret: String,
}

impl std::fmt::Debug for AddChannelKeyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AddChannelKeyRequest")
            .field("label", &self.label)
            .field("secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateChannelKeyRequest {
    enabled: Option<bool>,
    label: Option<String>,
    secret: Option<String>,
}

impl std::fmt::Debug for UpdateChannelKeyRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdateChannelKeyRequest")
            .field("enabled", &self.enabled)
            .field("label", &self.label)
            .field("secret", &self.secret.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpsertPricingRequest {
    display_name: String,
    #[serde(rename = "inputNanoPer1m")]
    input_nano_per_1m: i64,
    #[serde(default, rename = "cachedInputNanoPer1m")]
    cached_input_nano_per_1m: Option<i64>,
    #[serde(rename = "outputNanoPer1m")]
    output_nano_per_1m: i64,
    enabled: bool,
}

fn attach_req_id(mut err: ApiError, extensions: &Extensions) -> ApiError {
    if let Some(req_id) = extract_request_id(extensions) {
        err = err.with_request_id(req_id);
    }
    err
}

fn empty_no_content() -> Response {
    let mut resp = Response::new(Body::empty());
    *resp.status_mut() = StatusCode::NO_CONTENT;
    resp
}

fn validate_and_normalize_base_url(
    state: &AppState,
    raw_base_url: &str,
) -> Result<String, ApiError> {
    if raw_base_url.trim().is_empty() {
        return Err(
            ApiError::validation_failed("upstream baseUrl must not be empty")
                .with_field("baseUrl", "must not be empty"),
        );
    }
    ssrf::validate_upstream_url(
        raw_base_url,
        state.config.allow_private_upstream,
        state.config.dev,
    )
    .map_err(|ssrf_err| {
        let reason = ssrf_err.to_string();
        ApiError::ssrf_blocked(reason.clone()).with_field("baseUrl", reason)
    })
}

fn prepare_new_key(
    master_key: &[u8; 32],
    raw_label: &str,
    raw_secret: &str,
) -> Result<PreparedNewKey, ApiError> {
    let label = validate_key_label(raw_label)?;
    let secret = raw_secret.trim();
    if secret.is_empty() {
        return Err(
            ApiError::validation_failed("upstream API key secret must not be empty")
                .with_field("secret", "must not be empty"),
        );
    }
    let key_ciphertext = crypto::encrypt_secret(master_key, secret)
        .map_err(|_| ApiError::internal("failed to encrypt upstream API key"))?;
    let key_mask = crypto::mask_secret(secret);
    Ok(PreparedNewKey {
        label,
        key_ciphertext,
        key_mask,
    })
}

async fn list_channels_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
) -> Result<Response, ApiError> {
    let channels = repo::list_channels(&state.db.reader)
        .await
        .map_err(|e| attach_req_id(e, &extensions))?;
    Ok(Json(ListChannelsResponse {
        server_now_ms: now_ms(),
        channels,
    })
    .into_response())
}

async fn create_channel_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    ApiJson(req): ApiJson<CreateChannelRequest>,
) -> Result<Response, ApiError> {
    let result: Result<ChannelDto, ApiError> = async {
        let name = validate_channel_name(&req.name)?;
        let base_url = validate_and_normalize_base_url(&state, &req.base_url)?;
        let priority = validate_priority(req.priority)?;
        let weight = validate_weight(req.weight)?;
        let timeout_ms = validate_timeout_ms(req.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS))?;
        let model_map = normalize_model_map(&req.model_map)?;
        let enabled = req.enabled.unwrap_or(true);
        let inject_include_usage = req.inject_include_usage.unwrap_or(true);
        let upstream_protocol = req.upstream_protocol.unwrap_or_default();
        let use_outbound_proxy = req.use_outbound_proxy.unwrap_or(true);

        if req.initial_keys.len() > 50 {
            return Err(ApiError::validation_failed(
                "at most 50 initialKeys can be added per request",
            )
            .with_field("initialKeys", "maximum 50 initial keys"));
        }

        // Encrypt all initial secrets BEFORE opening the SQLite writer transaction!
        let mut initial_keys = Vec::with_capacity(req.initial_keys.len());
        for ik in &req.initial_keys {
            initial_keys.push(prepare_new_key(
                &state.config.master_key,
                &ik.label,
                &ik.secret,
            )?);
        }

        repo::create_channel(
            &state.db,
            CreateChannelParams {
                name,
                base_url,
                upstream_protocol,
                use_outbound_proxy,
                priority,
                weight,
                enabled,
                inject_include_usage,
                model_map,
                timeout_ms,
                initial_keys,
            },
            now_ms(),
        )
        .await
    }
    .await;

    let channel = result.map_err(|e| attach_req_id(e, &extensions))?;
    let mut resp = Json(SingleChannelResponse {
        server_now_ms: now_ms(),
        channel,
    })
    .into_response();
    *resp.status_mut() = StatusCode::CREATED;
    Ok(resp)
}

async fn update_channel_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path(channel_id): Path<String>,
    ApiJson(req): ApiJson<UpdateChannelRequest>,
) -> Result<Response, ApiError> {
    let result: Result<ChannelDto, ApiError> = async {
        let name = match &req.name {
            Some(raw) => Some(validate_channel_name(raw)?),
            None => None,
        };
        let base_url = match &req.base_url {
            Some(raw) => Some(validate_and_normalize_base_url(&state, raw)?),
            None => None,
        };
        let priority = match req.priority {
            Some(p) => Some(validate_priority(p)?),
            None => None,
        };
        let weight = match req.weight {
            Some(w) => Some(validate_weight(w)?),
            None => None,
        };
        let timeout_ms = match req.timeout_ms {
            Some(t) => Some(validate_timeout_ms(t)?),
            None => None,
        };
        let model_map = match &req.model_map {
            Some(mm) => Some(normalize_model_map(mm)?),
            None => None,
        };

        repo::update_channel(
            &state.db,
            channel_id.trim(),
            UpdateChannelParams {
                expected_version: req.expected_version,
                name,
                base_url,
                upstream_protocol: req.upstream_protocol,
                use_outbound_proxy: req.use_outbound_proxy,
                priority,
                weight,
                enabled: req.enabled,
                inject_include_usage: req.inject_include_usage,
                model_map,
                timeout_ms,
            },
            now_ms(),
        )
        .await
    }
    .await;

    let channel = result.map_err(|e| attach_req_id(e, &extensions))?;
    Ok(Json(SingleChannelResponse {
        server_now_ms: now_ms(),
        channel,
    })
    .into_response())
}

async fn delete_channel_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path(channel_id): Path<String>,
) -> Result<Response, ApiError> {
    repo::delete_channel(&state.db, channel_id.trim())
        .await
        .map_err(|e| attach_req_id(e, &extensions))?;
    Ok(empty_no_content())
}

async fn add_channel_key_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path(channel_id): Path<String>,
    ApiJson(req): ApiJson<AddChannelKeyRequest>,
) -> Result<Response, ApiError> {
    let result: Result<ChannelKeyDto, ApiError> = async {
        let prepared = prepare_new_key(&state.config.master_key, &req.label, &req.secret)?;
        repo::add_channel_key(&state.db, channel_id.trim(), prepared, now_ms()).await
    }
    .await;

    let key = result.map_err(|e| attach_req_id(e, &extensions))?;
    let mut resp = Json(SingleChannelKeyResponse {
        server_now_ms: now_ms(),
        key,
    })
    .into_response();
    *resp.status_mut() = StatusCode::CREATED;
    Ok(resp)
}

async fn clear_channel_key_cooldown_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path((channel_id, key_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let key =
        repo::clear_channel_key_cooldown(&state.db, channel_id.trim(), key_id.trim(), now_ms())
            .await
            .map_err(|e| attach_req_id(e, &extensions))?;

    Ok(Json(SingleChannelKeyResponse {
        server_now_ms: now_ms(),
        key,
    })
    .into_response())
}

async fn update_channel_key_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path((channel_id, key_id)): Path<(String, String)>,
    ApiJson(req): ApiJson<UpdateChannelKeyRequest>,
) -> Result<Response, ApiError> {
    let result: Result<ChannelKeyDto, ApiError> = async {
        let label = match &req.label {
            Some(raw) => Some(validate_key_label(raw)?),
            None => None,
        };
        let new_secret = match req.secret.as_deref().map(str::trim) {
            Some(s) if !s.is_empty() => {
                let ciphertext = crypto::encrypt_secret(&state.config.master_key, s)
                    .map_err(|_| ApiError::internal("failed to encrypt upstream API key"))?;
                let mask = crypto::mask_secret(s);
                Some((ciphertext, mask))
            }
            _ => None,
        };

        repo::update_channel_key(
            &state.db,
            channel_id.trim(),
            key_id.trim(),
            UpdateChannelKeyParams {
                enabled: req.enabled,
                label,
                new_secret,
            },
            now_ms(),
        )
        .await
    }
    .await;

    let key = result.map_err(|e| attach_req_id(e, &extensions))?;
    Ok(Json(SingleChannelKeyResponse {
        server_now_ms: now_ms(),
        key,
    })
    .into_response())
}

async fn delete_channel_key_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path((channel_id, key_id)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    repo::delete_channel_key(&state.db, channel_id.trim(), key_id.trim(), now_ms())
        .await
        .map_err(|e| attach_req_id(e, &extensions))?;
    Ok(empty_no_content())
}

async fn list_pricings_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
) -> Result<Response, ApiError> {
    let pricings = repo::list_pricings(&state.db.reader)
        .await
        .map_err(|e| attach_req_id(e, &extensions))?;
    Ok(Json(ListPricingsResponse {
        server_now_ms: now_ms(),
        pricings,
    })
    .into_response())
}

async fn upsert_pricing_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path(raw_model_id): Path<String>,
    ApiJson(req): ApiJson<UpsertPricingRequest>,
) -> Result<Response, ApiError> {
    let result: Result<ModelPricingDto, ApiError> = async {
        let model_id = validate_model_id(&raw_model_id)?;
        let display_name = validate_pricing_values(
            &req.display_name,
            req.input_nano_per_1m,
            req.cached_input_nano_per_1m,
            req.output_nano_per_1m,
        )?;
        repo::upsert_pricing(
            &state.db,
            &model_id,
            &display_name,
            req.input_nano_per_1m,
            req.cached_input_nano_per_1m,
            req.output_nano_per_1m,
            req.enabled,
            now_ms(),
        )
        .await
    }
    .await;

    let pricing = result.map_err(|e| attach_req_id(e, &extensions))?;
    Ok(Json(SinglePricingResponse {
        server_now_ms: now_ms(),
        pricing,
    })
    .into_response())
}

async fn delete_pricing_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path(raw_model_id): Path<String>,
) -> Result<Response, ApiError> {
    let model_id = validate_model_id(&raw_model_id).map_err(|e| attach_req_id(e, &extensions))?;
    repo::delete_pricing(&state.db, &model_id)
        .await
        .map_err(|e| attach_req_id(e, &extensions))?;
    Ok(empty_no_content())
}

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_PROBE_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_DISCOVERED_MODELS: usize = 100;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestChannelRequest {
    #[serde(default)]
    key_id: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TestChannelResponse {
    server_now_ms: i64,
    ok: bool,
    status_code: Option<u16>,
    latency_ms: i64,
    tested_key_mask: String,
    message: String,
    discovered_models: Vec<String>,
}

fn extract_discovered_models(body: &[u8]) -> Vec<String> {
    let Ok(parsed) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };

    let items = if let Some(arr) = parsed.get("data").and_then(Value::as_array) {
        Some(arr)
    } else if let Some(arr) = parsed.get("models").and_then(Value::as_array) {
        Some(arr)
    } else {
        parsed.as_array()
    };

    let Some(arr) = items else {
        return Vec::new();
    };

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for entry in arr {
        let raw_id = entry
            .get("id")
            .and_then(Value::as_str)
            .or_else(|| entry.get("name").and_then(Value::as_str))
            .or_else(|| entry.as_str());
        if let Some(id) = raw_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 128)
            && seen.insert(id.to_string())
        {
            out.push(id.to_string());
            if out.len() >= MAX_DISCOVERED_MODELS {
                break;
            }
        }
    }
    out
}

async fn read_probe_bytes(resp: reqwest::Response, max_bytes: usize, timeout: Duration) -> Vec<u8> {
    let mut stream = resp.bytes_stream();
    let mut buf = Vec::new();
    let fut = async {
        while let Some(Ok(chunk)) = stream.next().await {
            let take = max_bytes.saturating_sub(buf.len());
            if take == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..chunk.len().min(take)]);
            if buf.len() >= max_bytes {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(timeout, fut).await;
    buf
}

fn format_probe_error_summary(raw_bytes: &[u8], status: u16, active_secret: &str) -> String {
    let raw_msg = if let Ok(parsed) = serde_json::from_slice::<Value>(raw_bytes)
        && let Some(msg) = parsed
            .get("error")
            .and_then(|e| e.get("message"))
            .and_then(Value::as_str)
            .filter(|m| !m.trim().is_empty())
    {
        format!("HTTP {status}: {}", msg.trim())
    } else {
        let text = String::from_utf8_lossy(raw_bytes);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            format!("上游返回 HTTP {status}")
        } else {
            format!("HTTP {status}: {trimmed}")
        }
    };

    let redacted = crypto::redact_sensitive_text(&raw_msg, Some(active_secret), 200);
    if status == 404 {
        format!("{redacted}（提示：请检查 Base URL 是否漏填 /v1 或路径配置有误）")
    } else {
        redacted
    }
}

async fn test_channel_handler(
    State(state): State<AppState>,
    _admin: AdminUser,
    extensions: Extensions,
    Path(channel_id): Path<String>,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    let result: Result<TestChannelResponse, ApiError> = async {
        let raw_bytes = body.map_err(|_| ApiError::validation_failed("invalid request body"))?;
        let parsed_req: TestChannelRequest = if raw_bytes.iter().all(u8::is_ascii_whitespace) {
            TestChannelRequest::default()
        } else {
            serde_json::from_slice(&raw_bytes)
                .map_err(|err| ApiError::validation_failed(err.to_string()))?
        };

        let target = repo::load_channel_probe_target(
            &state.db.reader,
            &state.config.master_key,
            channel_id.trim(),
            parsed_req.key_id.as_deref(),
        )
        .await?;

        let normalized_url = ssrf::validate_upstream_url(
            &target.base_url,
            state.config.allow_private_upstream,
            state.config.dev,
        )
        .map_err(|ssrf_err| ApiError::ssrf_blocked(ssrf_err.to_string()))?;

        let secret = target.secret.expose_secret();

        if normalized_url.starts_with("mock://") {
            let lower_url = normalized_url.to_ascii_lowercase();
            let lower_sec = secret.to_ascii_lowercase();
            if lower_url.contains("error-429")
                || lower_url.contains("rate-limit")
                || lower_sec.contains("fail429")
            {
                return Ok(TestChannelResponse {
                    server_now_ms: now_ms(),
                    ok: false,
                    status_code: Some(429),
                    latency_ms: 2,
                    tested_key_mask: target.tested_key_mask,
                    message: "HTTP 429: mock upstream simulated rate limit".to_string(),
                    discovered_models: Vec::new(),
                });
            }
            if lower_url.contains("error-500")
                || lower_url.contains("error-502")
                || lower_sec.contains("fail500")
                || lower_sec.contains("fail502")
            {
                return Ok(TestChannelResponse {
                    server_now_ms: now_ms(),
                    ok: false,
                    status_code: Some(502),
                    latency_ms: 2,
                    tested_key_mask: target.tested_key_mask,
                    message: "HTTP 502: mock upstream simulated failure".to_string(),
                    discovered_models: Vec::new(),
                });
            }

            let models = repo::default_seed_model_ids();
            return Ok(TestChannelResponse {
                server_now_ms: now_ms(),
                ok: true,
                status_code: Some(200),
                latency_ms: 2,
                tested_key_mask: target.tested_key_mask,
                message: format!("连通正常，发现 {} 个可用模型", models.len()),
                discovered_models: models,
            });
        }

        let client = state.outbound_http_client(target.use_outbound_proxy);
        let req_builder = match target.upstream_protocol {
            ChannelProtocol::Openai => {
                let endpoint = format!("{}/models", normalized_url.trim_end_matches('/'));
                client
                    .get(&endpoint)
                    .header(header::AUTHORIZATION, format!("Bearer {secret}"))
                    .header(header::ACCEPT, "application/json")
            }
            ChannelProtocol::Anthropic => {
                let endpoint = build_anthropic_endpoint_url(&normalized_url, "models");
                client
                    .get(&endpoint)
                    .header("x-api-key", secret)
                    .header("anthropic-version", "2023-06-01")
                    .header(header::ACCEPT, "application/json")
            }
        };

        let started = Instant::now();
        let send_res = tokio::time::timeout(PROBE_TIMEOUT, req_builder.send()).await;
        let latency_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);

        let resp = match send_res {
            Ok(Ok(r)) => r,
            Ok(Err(err)) => {
                if let Some(ssrf_err) = ssrf::contains_ssrf_error(&err) {
                    return Err(ApiError::ssrf_blocked(ssrf_err.to_string()));
                }
                let safe_err = err.without_url();
                let msg = crypto::redact_sensitive_text(
                    &format!("连接上游失败: {safe_err}"),
                    Some(secret),
                    200,
                );
                return Ok(TestChannelResponse {
                    server_now_ms: now_ms(),
                    ok: false,
                    status_code: safe_err.status().map(|s| s.as_u16()),
                    latency_ms,
                    tested_key_mask: target.tested_key_mask,
                    message: msg,
                    discovered_models: Vec::new(),
                });
            }
            Err(_) => {
                return Ok(TestChannelResponse {
                    server_now_ms: now_ms(),
                    ok: false,
                    status_code: None,
                    latency_ms,
                    tested_key_mask: target.tested_key_mask,
                    message: "探测请求在 10 秒内超时".to_string(),
                    discovered_models: Vec::new(),
                });
            }
        };

        let status = resp.status();
        let code = status.as_u16();
        if !status.is_success() {
            let err_bytes = read_probe_bytes(resp, 4_096, Duration::from_secs(2)).await;
            let message = format_probe_error_summary(&err_bytes, code, secret);
            return Ok(TestChannelResponse {
                server_now_ms: now_ms(),
                ok: false,
                status_code: Some(code),
                latency_ms,
                tested_key_mask: target.tested_key_mask,
                message,
                discovered_models: Vec::new(),
            });
        }

        let remaining = PROBE_TIMEOUT
            .saturating_sub(started.elapsed())
            .max(Duration::from_millis(200));
        let body_bytes = read_probe_bytes(resp, MAX_PROBE_BODY_BYTES, remaining).await;
        let final_latency = i64::try_from(started.elapsed().as_millis()).unwrap_or(latency_ms);
        let discovered_models = extract_discovered_models(&body_bytes);
        let message = if discovered_models.is_empty() {
            format!("HTTP {code} 连通成功（未返回模型列表）")
        } else {
            format!("连通正常，发现 {} 个模型", discovered_models.len())
        };

        Ok(TestChannelResponse {
            server_now_ms: now_ms(),
            ok: true,
            status_code: Some(code),
            latency_ms: final_latency,
            tested_key_mask: target.tested_key_mask,
            message,
            discovered_models,
        })
    }
    .await;

    let payload = result.map_err(|e| attach_req_id(e, &extensions))?;
    Ok(Json(payload).into_response())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route(
            "/admin/channels",
            get(list_channels_handler).post(create_channel_handler),
        )
        .route(
            "/admin/channels/{id}",
            patch(update_channel_handler).delete(delete_channel_handler),
        )
        .route("/admin/channels/{id}/test", post(test_channel_handler))
        .route("/admin/channels/{id}/keys", post(add_channel_key_handler))
        .route(
            "/admin/channels/{id}/keys/{key_id}/clear-cooldown",
            post(clear_channel_key_cooldown_handler),
        )
        .route(
            "/admin/channels/{id}/keys/{key_id}",
            patch(update_channel_key_handler).delete(delete_channel_key_handler),
        )
        .route("/admin/pricings", get(list_pricings_handler))
        .route(
            "/admin/pricings/{model_id}",
            put(upsert_pricing_handler).delete(delete_pricing_handler),
        )
}
