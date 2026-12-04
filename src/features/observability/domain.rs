//! Pure domain logic, DTOs, cursor/filter parsers, Playground SSE frame encoders,
//! and the 1Hz 30-second sliding window aggregator for live traffic observability.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

use crate::features::proxy::{PlaygroundMessage, PlaygroundStreamEvent};
use crate::shared::error::ApiError;

pub(super) const LIVE_WINDOW_SECONDS: i64 = 30;
pub(super) const LIVE_RECENT_EVENTS_LIMIT: usize = 20;
const LIVE_SEEN_IDS_CAPACITY: usize = 512;
const DEFAULT_LOGS_LIMIT: i64 = 50;
const MIN_LOGS_LIMIT: i64 = 1;
const MAX_LOGS_LIMIT: i64 = 100;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiveEventDto {
    pub id: String,
    pub request_id: String,
    pub model: String,
    pub virtual_key_mask: String,
    pub channel_name: Option<String>,
    pub status_code: i64,
    pub duration_ms: i64,
    pub cost_nano_usd: i64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct RecordedLiveRequest {
    pub event: LiveEventDto,
    pub total_tokens: i64,
    pub is_error: bool,
}

/// Unified server/upstream failure predicate: HTTP 4xx/5xx OR midstream upstream failure
/// (`error_code` present and not client-initiated `'CLIENT_DISCONNECTED'`).
pub(crate) fn is_usage_error(status_code: i64, error_code: Option<&str>) -> bool {
    status_code >= 400 || error_code.is_some_and(|code| code != "CLIENT_DISCONNECTED")
}

#[derive(Debug)]
struct LiveHubInner {
    recent: Mutex<VecDeque<RecordedLiveRequest>>,
    tx: broadcast::Sender<RecordedLiveRequest>,
}

#[derive(Clone, Debug)]
pub struct LiveTrafficHub {
    inner: Arc<LiveHubInner>,
}

impl Default for LiveTrafficHub {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveTrafficHub {
    pub fn new() -> Self {
        let (tx, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(LiveHubInner {
                recent: Mutex::new(VecDeque::with_capacity(128)),
                tx,
            }),
        }
    }

    pub(crate) fn publish_completed(&self, item: RecordedLiveRequest) {
        {
            let mut guard = match self.inner.recent.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            if guard.len() >= 128 {
                guard.pop_front();
            }
            guard.push_back(item.clone());
        }
        let _ = self.inner.tx.send(item);
    }

    pub(crate) fn snapshot_recent(&self) -> Vec<RecordedLiveRequest> {
        let guard = match self.inner.recent.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.iter().cloned().collect()
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<RecordedLiveRequest> {
        self.inner.tx.subscribe()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WalletBucketDto {
    pub bucket_start_ms: i64,
    pub label: String,
    pub spend_nano_usd: i64,
    pub requests: i64,
    pub failed_requests: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct User24hAndBuckets {
    pub spend_24h_nano_usd: i64,
    pub buckets: Vec<WalletBucketDto>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TodayUsageSummary {
    pub today_spend_nano_usd: i64,
    pub today_requests: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct UsageLogDto {
    pub id: String,
    pub request_id: String,
    pub user_id: String,
    pub virtual_key_id: Option<String>,
    pub virtual_key_mask: String,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
    pub model: String,
    pub is_stream: bool,
    pub status_code: i64,
    pub error_code: Option<String>,
    pub prompt_tokens: i64,
    pub cached_tokens: i64,
    pub completion_tokens: i64,
    pub is_estimated_usage: bool,
    pub cost_nano_usd: i64,
    pub ttft_ms: Option<i64>,
    pub duration_ms: i64,
    pub failover_attempts: i64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ListLogsResponse {
    pub server_now_ms: i64,
    pub items: Vec<UsageLogDto>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiveTrafficBucketDto {
    pub second_epoch: i64,
    pub label: String,
    pub requests: i64,
    pub errors: i64,
    pub tokens: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiveMetaEvent {
    pub server_now_ms: i64,
    pub buckets: Vec<LiveTrafficBucketDto>,
    pub recent_events: Vec<LiveEventDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LiveTickEvent {
    pub server_now_ms: i64,
    pub bucket: LiveTrafficBucketDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub latest_event: Option<LiveEventDto>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct LiveShutdownDonePayload {
    pub reason: &'static str,
}

pub(super) fn utc_month_day_label(epoch_ms: i64) -> String {
    const MS_PER_DAY: i64 = 86_400_000;
    let days = epoch_ms.div_euclid(MS_PER_DAY);
    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm, pure integer)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = u32::try_from(z - era * 146_097).unwrap_or(0);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{month:02}-{day:02}")
}

pub(super) fn utc_hms_label(second_epoch: i64) -> String {
    let sec_of_day = second_epoch.rem_euclid(86_400);
    let hours = sec_of_day / 3_600;
    let minutes = (sec_of_day % 3_600) / 60;
    let seconds = sec_of_day % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LogCursor {
    pub created_at_ms: i64,
    pub id: String,
}

pub(super) fn parse_log_cursor(raw: &str) -> Result<LogCursor, ApiError> {
    let Some((ts_str, id_str)) = raw.split_once(':') else {
        return Err(ApiError::validation_failed(
            "invalid cursor format; expected '{createdAtMs}:{id}'",
        )
        .with_field("cursor", "must match '{createdAtMs}:{id}'"));
    };
    if ts_str.is_empty()
        || ts_str.trim() != ts_str
        || id_str.trim().is_empty()
        || id_str.trim() != id_str
    {
        return Err(ApiError::validation_failed(
            "invalid cursor format; expected '{createdAtMs}:{id}'",
        )
        .with_field("cursor", "timestamp and id must be non-empty"));
    }
    let created_at_ms = ts_str.parse::<i64>().map_err(|_| {
        ApiError::validation_failed("invalid cursor timestamp")
            .with_field("cursor", "createdAtMs must be a valid integer")
    })?;
    if created_at_ms < 0 {
        return Err(ApiError::validation_failed("invalid cursor timestamp")
            .with_field("cursor", "createdAtMs must be non-negative"));
    }
    Ok(LogCursor {
        created_at_ms,
        id: id_str.to_string(),
    })
}

pub(super) fn format_log_cursor(created_at_ms: i64, id: &str) -> String {
    format!("{created_at_ms}:{id}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LogStatusFilter {
    All,
    Ok,
    Error,
}

pub(super) fn parse_status_filter(raw: Option<&str>) -> Result<LogStatusFilter, ApiError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") => Ok(LogStatusFilter::All),
        Some("ok") => Ok(LogStatusFilter::Ok),
        Some("error") => Ok(LogStatusFilter::Error),
        Some(_) => Err(ApiError::validation_failed(
            "invalid status filter; expected 'all', 'ok', or 'error'",
        )
        .with_field("status", "must be one of: all, ok, error")),
    }
}

pub(super) fn clamp_logs_limit(raw: Option<i64>) -> usize {
    let clamped = raw
        .unwrap_or(DEFAULT_LOGS_LIMIT)
        .clamp(MIN_LOGS_LIMIT, MAX_LOGS_LIMIT);
    usize::try_from(clamped).unwrap_or(50)
}

/// Escapes `\`, `%`, and `_` so SQLite `LIKE ? ESCAPE '\'` treats user search strings literally.
pub(super) fn escape_sqlite_like(raw: &str) -> String {
    let mut escaped = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' | '%' | '_' => {
                escaped.push('\\');
                escaped.push(ch);
            }
            other => escaped.push(other),
        }
    }
    escaped
}

#[derive(Debug)]
pub(super) struct LiveWindowAggregator {
    buckets_by_sec: BTreeMap<i64, LiveTrafficBucketDto>,
    seen_order: VecDeque<String>,
    seen_ids: HashSet<String>,
}

impl LiveWindowAggregator {
    pub fn from_snapshot(
        now_ms: i64,
        candidates: Vec<RecordedLiveRequest>,
    ) -> (Self, LiveMetaEvent) {
        let now_sec = now_ms.div_euclid(1_000);
        let start_sec = now_sec - (LIVE_WINDOW_SECONDS - 1);

        let mut agg = Self {
            buckets_by_sec: BTreeMap::new(),
            seen_order: VecDeque::with_capacity(LIVE_SEEN_IDS_CAPACITY),
            seen_ids: HashSet::with_capacity(LIVE_SEEN_IDS_CAPACITY),
        };

        for sec in start_sec..=now_sec {
            agg.buckets_by_sec.insert(
                sec,
                LiveTrafficBucketDto {
                    second_epoch: sec,
                    label: utc_hms_label(sec),
                    requests: 0,
                    errors: 0,
                    tokens: 0,
                },
            );
        }

        let mut deduped = Vec::with_capacity(candidates.len());
        for item in candidates {
            if agg.mark_seen(&item.event.id) {
                let sec = item.event.created_at_ms.div_euclid(1_000);
                if (start_sec..=now_sec).contains(&sec) {
                    agg.accumulate_into_second(sec, item.is_error, item.total_tokens.max(0));
                }
                deduped.push(item.event);
            }
        }

        deduped.sort_by(|a, b| {
            b.created_at_ms
                .cmp(&a.created_at_ms)
                .then_with(|| b.id.cmp(&a.id))
        });
        deduped.truncate(LIVE_RECENT_EVENTS_LIMIT);

        let buckets: Vec<LiveTrafficBucketDto> = (start_sec..=now_sec)
            .map(|sec| {
                agg.buckets_by_sec
                    .get(&sec)
                    .cloned()
                    .unwrap_or_else(|| LiveTrafficBucketDto {
                        second_epoch: sec,
                        label: utc_hms_label(sec),
                        requests: 0,
                        errors: 0,
                        tokens: 0,
                    })
            })
            .collect();

        let meta = LiveMetaEvent {
            server_now_ms: now_ms,
            buckets,
            recent_events: deduped,
        };
        (agg, meta)
    }

    pub fn record_live_request(
        &mut self,
        now_ms: i64,
        item: RecordedLiveRequest,
    ) -> Option<LiveTickEvent> {
        if !self.mark_seen(&item.event.id) {
            return None;
        }
        let sec = if item.event.created_at_ms > 0 {
            item.event.created_at_ms.div_euclid(1_000)
        } else {
            now_ms.div_euclid(1_000)
        };
        let bucket = self.accumulate_into_second(sec, item.is_error, item.total_tokens.max(0));
        self.prune_old_buckets(now_ms.div_euclid(1_000).max(sec));
        Some(LiveTickEvent {
            server_now_ms: now_ms,
            bucket,
            latest_event: Some(item.event),
        })
    }

    pub fn tick_second(&mut self, now_ms: i64) -> LiveTickEvent {
        let now_sec = now_ms.div_euclid(1_000);
        let bucket = self
            .buckets_by_sec
            .entry(now_sec)
            .or_insert_with(|| LiveTrafficBucketDto {
                second_epoch: now_sec,
                label: utc_hms_label(now_sec),
                requests: 0,
                errors: 0,
                tokens: 0,
            })
            .clone();
        self.prune_old_buckets(now_sec);
        LiveTickEvent {
            server_now_ms: now_ms,
            bucket,
            latest_event: None,
        }
    }

    fn mark_seen(&mut self, id: &str) -> bool {
        if self.seen_ids.contains(id) {
            return false;
        }
        if self.seen_order.len() >= LIVE_SEEN_IDS_CAPACITY
            && let Some(evicted) = self.seen_order.pop_front()
        {
            self.seen_ids.remove(&evicted);
        }
        let owned = id.to_string();
        self.seen_ids.insert(owned.clone());
        self.seen_order.push_back(owned);
        true
    }

    fn accumulate_into_second(
        &mut self,
        sec: i64,
        is_error: bool,
        tokens: i64,
    ) -> LiveTrafficBucketDto {
        let entry = self
            .buckets_by_sec
            .entry(sec)
            .or_insert_with(|| LiveTrafficBucketDto {
                second_epoch: sec,
                label: utc_hms_label(sec),
                requests: 0,
                errors: 0,
                tokens: 0,
            });
        entry.requests = entry.requests.saturating_add(1);
        if is_error {
            entry.errors = entry.errors.saturating_add(1);
        }
        entry.tokens = entry.tokens.saturating_add(tokens.max(0));
        entry.clone()
    }

    fn prune_old_buckets(&mut self, latest_sec: i64) {
        let min_keep_sec = latest_sec.saturating_sub(LIVE_WINDOW_SECONDS * 2);
        self.buckets_by_sec.retain(|&sec, _| sec >= min_keep_sec);
    }
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlaygroundCompletionRequest {
    pub virtual_key_id: Option<String>,
    pub raw_api_key: Option<String>,
    pub model: String,
    pub messages: Vec<PlaygroundMessageInput>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub stream: Option<bool>,
}

impl std::fmt::Debug for PlaygroundCompletionRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlaygroundCompletionRequest")
            .field("virtual_key_id", &self.virtual_key_id)
            .field(
                "raw_api_key",
                &self.raw_api_key.as_ref().map(|_| "[REDACTED]"),
            )
            .field("model", &self.model)
            .field("messages_count", &self.messages.len())
            .field("max_tokens", &self.max_tokens)
            .field("temperature", &self.temperature)
            .field("stream", &self.stream)
            .finish()
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlaygroundMessageInput {
    pub role: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PlaygroundCredentialSelector {
    VirtualKeyId(String),
    RawApiKey(String),
}

#[derive(Debug, Clone)]
pub(super) struct ValidatedPlaygroundInput {
    pub credential: PlaygroundCredentialSelector,
    pub model: String,
    pub messages: Vec<PlaygroundMessage>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f64>,
    pub stream: bool,
}

pub(super) fn validate_playground_request(
    req: PlaygroundCompletionRequest,
) -> Result<ValidatedPlaygroundInput, ApiError> {
    let model = req.model.trim().to_string();
    if model.is_empty() {
        return Err(ApiError::validation_failed("model must not be empty")
            .with_field("model", "model is required"));
    }

    if req.messages.is_empty() {
        return Err(
            ApiError::validation_failed("messages must contain at least one item")
                .with_field("messages", "at least one message is required"),
        );
    }

    let mut messages = Vec::with_capacity(req.messages.len());
    for msg in req.messages {
        let role = msg.role.trim().to_string();
        if !matches!(role.as_str(), "system" | "user" | "assistant") {
            return Err(ApiError::validation_failed(
                "message role must be 'system', 'user', or 'assistant'",
            )
            .with_field("messages", "invalid message role"));
        }
        messages.push(PlaygroundMessage {
            role,
            content: msg.content,
        });
    }

    if let Some(0) = req.max_tokens {
        return Err(ApiError::validation_failed("maxTokens must be at least 1")
            .with_field("maxTokens", "must be >= 1"));
    }

    if let Some(temp) = req.temperature
        && (!temp.is_finite() || !(0.0..=2.0).contains(&temp))
    {
        return Err(
            ApiError::validation_failed("temperature must be between 0.0 and 2.0")
                .with_field("temperature", "must be a finite number in [0.0, 2.0]"),
        );
    }

    let key_id = req
        .virtual_key_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let raw_key = req
        .raw_api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let credential = match (key_id, raw_key) {
        (Some(id), None) => PlaygroundCredentialSelector::VirtualKeyId(id.to_string()),
        (None, Some(raw)) => PlaygroundCredentialSelector::RawApiKey(raw.to_string()),
        (Some(_), Some(_)) => {
            return Err(ApiError::validation_failed(
                "provide either virtualKeyId or rawApiKey, not both",
            )
            .with_field("virtualKeyId", "mutually exclusive with rawApiKey"));
        }
        (None, None) => {
            return Err(ApiError::validation_failed(
                "either virtualKeyId or rawApiKey is required",
            )
            .with_field("virtualKeyId", "credential is required"));
        }
    };

    Ok(ValidatedPlaygroundInput {
        credential,
        model,
        messages,
        max_tokens: req.max_tokens,
        temperature: req.temperature,
        stream: req.stream.unwrap_or(true),
    })
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaygroundMetaFramePayload {
    request_id: String,
    server_now_ms: i64,
    model: String,
    key_mask: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaygroundDeltaFramePayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaygroundDoneFramePayload {
    ttft_ms: i64,
    duration_ms: i64,
    prompt_tokens: u64,
    cached_tokens: u64,
    completion_tokens: u64,
    is_estimated_usage: bool,
    cost_nano_usd: i64,
    tps: f64,
    balance_after_nano_usd: i64,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct PlaygroundErrorFramePayload {
    code: String,
    message: String,
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    retry_after_sec: Option<u64>,
}

/// Converts internal `PlaygroundStreamEvent` enum variants into flat SSE `(event_name, json_data)`
/// frames strictly aligned with `docs/contracts.md` Section 4 & `web/src/shared/types.ts`.
pub(super) fn encode_playground_sse_frame(ev: PlaygroundStreamEvent) -> (&'static str, String) {
    match ev {
        PlaygroundStreamEvent::Meta {
            request_id,
            server_now_ms,
            model,
            key_mask,
        } => {
            let payload = PlaygroundMetaFramePayload {
                request_id,
                server_now_ms,
                model,
                key_mask,
            };
            let data = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
            ("meta", data)
        }
        PlaygroundStreamEvent::Delta { content, reasoning } => {
            let payload = PlaygroundDeltaFramePayload { content, reasoning };
            let data = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
            ("delta", data)
        }
        PlaygroundStreamEvent::Done {
            ttft_ms,
            duration_ms,
            prompt_tokens,
            cached_tokens,
            completion_tokens,
            is_estimated_usage,
            cost_nano_usd,
            tps,
            balance_after_nano_usd,
        } => {
            let safe_tps = if tps.is_finite() && tps >= 0.0 {
                tps
            } else {
                0.0
            };
            let payload = PlaygroundDoneFramePayload {
                ttft_ms: ttft_ms.max(0),
                duration_ms: duration_ms.max(0),
                prompt_tokens,
                cached_tokens,
                completion_tokens,
                is_estimated_usage,
                cost_nano_usd,
                tps: safe_tps,
                balance_after_nano_usd,
            };
            let data = serde_json::to_string(&payload).unwrap_or_else(|_| "{}".to_string());
            ("done", data)
        }
        PlaygroundStreamEvent::Error {
            status,
            code,
            message,
            retry_after_sec,
        } => {
            let payload = PlaygroundErrorFramePayload {
                code,
                message,
                status,
                retry_after_sec,
            };
            let data = serde_json::to_string(&payload).unwrap_or_else(|_| {
                r#"{"code":"INTERNAL_ERROR","message":"serialization error","status":500}"#
                    .to_string()
            });
            ("error", data)
        }
    }
}
