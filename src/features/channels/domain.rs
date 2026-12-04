//! Pure domain state machines for upstream channel model resolution, priority/weight/key
//! round-robin candidate selection, exponential cooldown backoff, and input validation.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::shared::error::ApiError;

const MAX_BACKOFF_COOLDOWN_MS: i64 = 300_000;
const MAX_RETRY_AFTER_SECS: u64 = 3_600;
const MAX_SWRR_PERIOD: u64 = 4_096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ChannelProtocol {
    #[default]
    Openai,
    Anthropic,
}

impl ChannelProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Openai => "openai",
            Self::Anthropic => "anthropic",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "openai" => Some(Self::Openai),
            "anthropic" => Some(Self::Anthropic),
            _ => None,
        }
    }
}

pub(super) fn build_anthropic_endpoint_url(base_url: &str, subpath_after_v1: &str) -> String {
    let base = base_url.trim_end_matches('/');
    let sub = subpath_after_v1.trim_start_matches('/');
    if base.ends_with("/v1") {
        format!("{base}/{sub}")
    } else {
        format!("{base}/v1/{sub}")
    }
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct UpstreamSecret(String);

impl UpstreamSecret {
    pub(crate) fn new(secret: String) -> Self {
        Self(secret)
    }

    pub(crate) fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for UpstreamSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED_UPSTREAM_SECRET]")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RoutableKeySlot {
    pub id: String,
    pub key_mask: String,
    pub key_ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RoutableChannel {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub upstream_protocol: ChannelProtocol,
    pub use_outbound_proxy: bool,
    pub priority: i64,
    pub weight: i64,
    pub timeout_ms: i64,
    pub inject_include_usage: bool,
    pub upstream_model: String,
    pub healthy_keys: Vec<RoutableKeySlot>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SelectedSlot {
    pub channel_id: String,
    pub channel_name: String,
    pub base_url: String,
    pub upstream_protocol: ChannelProtocol,
    pub use_outbound_proxy: bool,
    pub priority: i64,
    pub weight: i64,
    pub timeout_ms: i64,
    pub inject_include_usage: bool,
    pub upstream_model: String,
    pub key_id: String,
    pub key_mask: String,
    pub key_ciphertext: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct RouteCursors {
    pub tier_cursor: u64,
    pub key_cursors: HashMap<String, u64>,
}

/// Resolves a logical model ID against a channel's `model_map`:
/// - Empty `model_map` (`{}`) acts as a pass-through wildcard (`logical -> logical`).
/// - Non-empty `model_map` matches only explicitly listed `logical_model` keys (or `"*"` if set).
pub(super) fn resolve_upstream_model(
    model_map: &BTreeMap<String, String>,
    logical_model: &str,
) -> Option<String> {
    let trimmed_logical = logical_model.trim();
    if trimmed_logical.is_empty() {
        return None;
    }

    if model_map.is_empty() {
        return Some(trimmed_logical.to_string());
    }

    if let Some(mapped) = model_map.get(trimmed_logical) {
        let target = mapped.trim();
        return Some(if target.is_empty() || target == "*" {
            trimmed_logical.to_string()
        } else {
            target.to_string()
        });
    }

    if let Some(wildcard) = model_map.get("*") {
        let target = wildcard.trim();
        return Some(if target.is_empty() || target == "*" {
            trimmed_logical.to_string()
        } else {
            target.to_string()
        });
    }

    None
}

/// Pure candidate planner:
/// 1. Stratifies channels by `priority ASC` (smaller integer = higher priority, e.g. P1 before P2).
/// 2. Orders channels within each priority tier via Smooth Weighted Round-Robin (`weight`).
/// 3. Rotates each channel's healthy keys using its atomic cursor and interleaves across the
///    tier to yield up to `max_attempts` distinct `(channel, upstream_model, key)` candidates.
pub(super) fn plan_route_candidates(
    channels: &[RoutableChannel],
    cursors: &RouteCursors,
    max_attempts: usize,
) -> Vec<SelectedSlot> {
    if max_attempts == 0 || channels.is_empty() {
        return Vec::new();
    }

    let mut tiers: BTreeMap<i64, Vec<&RoutableChannel>> = BTreeMap::new();
    for ch in channels {
        if !ch.healthy_keys.is_empty() {
            tiers.entry(ch.priority).or_default().push(ch);
        }
    }

    let mut out = Vec::with_capacity(max_attempts);
    for (_priority, mut tier_channels) in tiers {
        tier_channels.sort_by(|a, b| a.id.cmp(&b.id));
        let ordered_channels = order_tier_by_smooth_wrr(&tier_channels, cursors.tier_cursor);

        let rotated_pools: Vec<(&RoutableChannel, Vec<&RoutableKeySlot>)> = ordered_channels
            .into_iter()
            .map(|ch| {
                let len = ch.healthy_keys.len();
                let start = usize::try_from(
                    cursors
                        .key_cursors
                        .get(&ch.id)
                        .copied()
                        .unwrap_or(0)
                        .rem_euclid(u64::try_from(len).unwrap_or(1)),
                )
                .unwrap_or(0);
                let rotated: Vec<&RoutableKeySlot> = ch.healthy_keys[start..]
                    .iter()
                    .chain(ch.healthy_keys[..start].iter())
                    .collect();
                (ch, rotated)
            })
            .collect();

        let max_pool_depth = rotated_pools
            .iter()
            .map(|(_, keys)| keys.len())
            .max()
            .unwrap_or(0);

        for pass in 0..max_pool_depth {
            for (ch, rotated_keys) in &rotated_pools {
                if let Some(slot) = rotated_keys.get(pass) {
                    out.push(SelectedSlot {
                        channel_id: ch.id.clone(),
                        channel_name: ch.name.clone(),
                        base_url: ch.base_url.clone(),
                        upstream_protocol: ch.upstream_protocol,
                        use_outbound_proxy: ch.use_outbound_proxy,
                        priority: ch.priority,
                        weight: ch.weight,
                        timeout_ms: ch.timeout_ms,
                        inject_include_usage: ch.inject_include_usage,
                        upstream_model: ch.upstream_model.clone(),
                        key_id: slot.id.clone(),
                        key_mask: slot.key_mask.clone(),
                        key_ciphertext: slot.key_ciphertext.clone(),
                    });
                    if out.len() >= max_attempts {
                        return out;
                    }
                }
            }
        }
    }

    out
}

fn order_tier_by_smooth_wrr<'a>(
    tier: &[&'a RoutableChannel],
    cursor: u64,
) -> Vec<&'a RoutableChannel> {
    let n = tier.len();
    if n <= 1 {
        return tier.to_vec();
    }

    let raw_weights: Vec<u64> = tier
        .iter()
        .map(|ch| u64::try_from(ch.weight.clamp(1, 1_000)).unwrap_or(1))
        .collect();
    let divisor = raw_weights
        .iter()
        .copied()
        .fold(raw_weights[0], gcd_u64)
        .max(1);

    let mut norm_weights: Vec<u64> = raw_weights.iter().map(|w| (w / divisor).max(1)).collect();
    let raw_total: u64 = norm_weights.iter().sum();

    if raw_total > MAX_SWRR_PERIOD {
        let max_w = norm_weights.iter().copied().max().unwrap_or(1).max(1);
        norm_weights = norm_weights
            .into_iter()
            .map(|w| ((w.saturating_mul(64)) / max_w).max(1))
            .collect();
    }

    let period: u64 = norm_weights.iter().sum::<u64>().max(1);
    let total_i64 = i64::try_from(period).unwrap_or(i64::MAX);
    let steps = (cursor % period) + 1;

    let mut current = vec![0_i64; n];
    let mut winner_idx = 0_usize;

    for _ in 0..steps {
        for (idx, cur) in current.iter_mut().enumerate() {
            let w = i64::try_from(norm_weights[idx]).unwrap_or(1);
            *cur = cur.saturating_add(w);
        }

        let mut best = 0_usize;
        for idx in 1..n {
            let better = current[idx] > current[best]
                || (current[idx] == current[best] && norm_weights[idx] > norm_weights[best]);
            if better {
                best = idx;
            }
        }

        current[best] = current[best].saturating_sub(total_i64);
        winner_idx = best;
    }

    let mut rest_indices: Vec<usize> = (0..n).filter(|&i| i != winner_idx).collect();
    rest_indices.sort_by(|&a, &b| {
        let next_a = current[a].saturating_add(i64::try_from(norm_weights[a]).unwrap_or(1));
        let next_b = current[b].saturating_add(i64::try_from(norm_weights[b]).unwrap_or(1));
        next_b
            .cmp(&next_a)
            .then_with(|| norm_weights[b].cmp(&norm_weights[a]))
            .then_with(|| a.cmp(&b))
    });

    let mut ordered = Vec::with_capacity(n);
    ordered.push(tier[winner_idx]);
    for idx in rest_indices {
        ordered.push(tier[idx]);
    }
    ordered
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Pure exponential backoff cooldown calculator for upstream `429 / 5xx` and transport errors.
///
/// - Base exponential schedule (`consecutive_failures` = 1, 2, 3, 4, 5+):
///   `15s -> 30s -> 60s -> 120s -> 300s` (capped at `300s`).
/// - Upstream `401 / 403` authentication errors immediately apply the `300s` cap.
/// - When `retry_after_secs` is present (`> 0`), respects `Retry-After` (clamped to `1s..=3600s`),
///   taking `max(exponential_backoff, retry_after)` on repeated failures (`>= 2`).
pub(crate) fn compute_cooldown_until_ms(
    now_ms: i64,
    consecutive_failures: i64,
    status_code: Option<u16>,
    retry_after_secs: Option<u64>,
) -> i64 {
    let exp_ms = if matches!(status_code, Some(401 | 403)) {
        MAX_BACKOFF_COOLDOWN_MS
    } else {
        match consecutive_failures {
            ..=1 => 15_000,
            2 => 30_000,
            3 => 60_000,
            4 => 120_000,
            _ => MAX_BACKOFF_COOLDOWN_MS,
        }
    };

    let cooldown_ms = match retry_after_secs.filter(|&s| s > 0) {
        Some(secs) => {
            let clamped_secs = secs.clamp(1, MAX_RETRY_AFTER_SECS);
            let retry_ms = i64::try_from(clamped_secs)
                .unwrap_or(3_600)
                .saturating_mul(1_000);
            if consecutive_failures <= 1 {
                retry_ms
            } else {
                exp_ms.max(retry_ms)
            }
        }
        None => exp_ms,
    };

    now_ms.saturating_add(cooldown_ms)
}

pub(super) fn validate_channel_name(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 128 {
        return Err(ApiError::validation_failed(
            "channel name must be between 1 and 128 characters",
        )
        .with_field("name", "must be between 1 and 128 characters"));
    }
    Ok(trimmed.to_string())
}

pub(super) fn validate_key_label(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > 128 {
        return Err(
            ApiError::validation_failed("key label must be at most 128 characters")
                .with_field("label", "must be at most 128 characters"),
        );
    }
    Ok(trimmed.to_string())
}

pub(super) fn validate_priority(priority: i64) -> Result<i64, ApiError> {
    if !(1..=1_000).contains(&priority) {
        return Err(
            ApiError::validation_failed("channel priority must be between 1 and 1000")
                .with_field("priority", "must be between 1 and 1000"),
        );
    }
    Ok(priority)
}

pub(super) fn validate_weight(weight: i64) -> Result<i64, ApiError> {
    if !(1..=1_000).contains(&weight) {
        return Err(
            ApiError::validation_failed("channel weight must be between 1 and 1000")
                .with_field("weight", "must be between 1 and 1000"),
        );
    }
    Ok(weight)
}

pub(super) fn validate_timeout_ms(timeout_ms: i64) -> Result<i64, ApiError> {
    if !(1_000..=300_000).contains(&timeout_ms) {
        return Err(ApiError::validation_failed(
            "channel timeoutMs must be between 1000 and 300000",
        )
        .with_field("timeoutMs", "must be between 1000 and 300000"));
    }
    Ok(timeout_ms)
}

pub(super) fn normalize_model_map(
    raw: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, ApiError> {
    let mut out = BTreeMap::new();
    for (k, v) in raw {
        let key = k.trim();
        let val = v.trim();
        if key.is_empty() || key.len() > 128 {
            return Err(ApiError::validation_failed(
                "modelMap logical model key must not be empty",
            )
            .with_field("modelMap", "logical model key must be 1..=128 chars"));
        }
        if val.len() > 128 {
            return Err(ApiError::validation_failed(
                "modelMap target model exceeds 128 characters",
            )
            .with_field("modelMap", "target model must be <= 128 chars"));
        }
        let target = if val.is_empty() { key } else { val };
        out.insert(key.to_string(), target.to_string());
    }
    Ok(out)
}

pub(super) fn validate_model_id(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(ApiError::validation_failed(
            "modelId must be 1..=128 non-whitespace characters",
        )
        .with_field("modelId", "must be 1..=128 non-whitespace characters"));
    }
    Ok(trimmed.to_string())
}

pub(super) fn validate_pricing_values(
    display_name: &str,
    input_nano_per_1m: i64,
    cached_input_nano_per_1m: Option<i64>,
    output_nano_per_1m: i64,
) -> Result<String, ApiError> {
    let trimmed_name = display_name.trim();
    if trimmed_name.is_empty() || trimmed_name.chars().count() > 128 {
        return Err(ApiError::validation_failed(
            "displayName must be between 1 and 128 characters",
        )
        .with_field("displayName", "must be between 1 and 128 characters"));
    }
    if input_nano_per_1m < 0 {
        return Err(ApiError::validation_failed("inputNanoPer1m must be >= 0")
            .with_field("inputNanoPer1m", "must be >= 0"));
    }
    if let Some(cached_nano) = cached_input_nano_per_1m
        && cached_nano < 0
    {
        return Err(
            ApiError::validation_failed("cachedInputNanoPer1m must be >= 0")
                .with_field("cachedInputNanoPer1m", "must be >= 0"),
        );
    }
    if output_nano_per_1m < 0 {
        return Err(ApiError::validation_failed("outputNanoPer1m must be >= 0")
            .with_field("outputNanoPer1m", "must be >= 0"));
    }
    Ok(trimmed_name.to_string())
}

pub(super) fn sanitize_error_summary(raw: &str) -> String {
    crate::shared::crypto::redact_sensitive_text(raw, None, 256)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn make_channel(
        id: &str,
        priority: i64,
        weight: i64,
        upstream_model: &str,
        key_ids: &[&str],
    ) -> RoutableChannel {
        RoutableChannel {
            id: id.to_string(),
            name: format!("Channel {id}"),
            base_url: format!("https://{id}.example.com/v1"),
            upstream_protocol: ChannelProtocol::Openai,
            use_outbound_proxy: true,
            priority,
            weight,
            timeout_ms: 30_000,
            inject_include_usage: true,
            upstream_model: upstream_model.to_string(),
            healthy_keys: key_ids
                .iter()
                .map(|kid| RoutableKeySlot {
                    id: (*kid).to_string(),
                    key_mask: format!("sk-{kid}...0000"),
                    key_ciphertext: vec![1, 2, 3],
                })
                .collect(),
        }
    }

    #[test]
    fn model_map_resolves_wildcard_empty_and_explicit_mappings() {
        let empty = BTreeMap::new();
        assert_eq!(
            resolve_upstream_model(&empty, "gpt-4o-mini"),
            Some("gpt-4o-mini".to_string())
        );

        let mut explicit = BTreeMap::new();
        explicit.insert("gpt-4o".to_string(), "gpt-4o-2024-11-20".to_string());
        assert_eq!(
            resolve_upstream_model(&explicit, "gpt-4o"),
            Some("gpt-4o-2024-11-20".to_string())
        );
        assert_eq!(resolve_upstream_model(&explicit, "deepseek-v3"), None);

        explicit.insert("*".to_string(), "*".to_string());
        assert_eq!(
            resolve_upstream_model(&explicit, "deepseek-v3"),
            Some("deepseek-v3".to_string())
        );
    }

    #[test]
    fn priority_tiers_weighted_channels_and_key_pool_round_robin_without_duplicates() {
        let ch_heavy = make_channel("p1_heavy", 1, 300, "gpt-4o-2024-11-20", &["hk1", "hk2"]);
        let ch_light = make_channel("p1_light", 1, 100, "gpt-4o-2024-11-20", &["lk1"]);
        let ch_backup = make_channel("p2_backup", 2, 100, "gpt-4o", &["bk1", "bk2"]);
        let channels = vec![ch_backup, ch_light, ch_heavy];

        // Across 4 consecutive requests, P1 primary winner must match 3:1 weight ratio (3 heavy, 1 light)
        let mut p1_heavy_wins = 0;
        let mut p1_light_wins = 0;
        for step in 0..4_u64 {
            let mut key_cursors = HashMap::new();
            key_cursors.insert("p1_heavy".to_string(), step);
            key_cursors.insert("p1_light".to_string(), step);
            key_cursors.insert("p2_backup".to_string(), step);
            let cursors = RouteCursors {
                tier_cursor: step,
                key_cursors,
            };
            let planned = plan_route_candidates(&channels, &cursors, 3);
            assert_eq!(planned.len(), 3);
            assert!(planned.iter().all(|c| c.priority == 1));
            let unique_keys: std::collections::HashSet<&str> =
                planned.iter().map(|c| c.key_id.as_str()).collect();
            assert_eq!(unique_keys.len(), 3, "candidates must never repeat a key");

            match planned[0].channel_id.as_str() {
                "p1_heavy" => p1_heavy_wins += 1,
                "p1_light" => p1_light_wins += 1,
                other => panic!("unexpected primary channel {other}"),
            }
        }
        assert_eq!(p1_heavy_wins, 3);
        assert_eq!(p1_light_wins, 1);

        // When P1 only has 1 healthy key total, candidate #2 & #3 fall through to P2 backup!
        let p1_single = make_channel("p1_only", 1, 100, "gpt-4o", &["p1_k1"]);
        let p2_pool = make_channel("p2_pool", 2, 100, "gpt-4o", &["p2_k1", "p2_k2"]);
        let mut kc = HashMap::new();
        kc.insert("p2_pool".to_string(), 1);
        let fallback_plan = plan_route_candidates(
            &[p2_pool, p1_single],
            &RouteCursors {
                tier_cursor: 0,
                key_cursors: kc,
            },
            3,
        );
        let ids: Vec<&str> = fallback_plan.iter().map(|c| c.key_id.as_str()).collect();
        assert_eq!(ids, vec!["p1_k1", "p2_k2", "p2_k1"]);
    }

    #[test]
    fn exponential_cooldown_caps_at_300s_and_honors_retry_after() {
        let now = 1_700_000_000_000_i64;
        assert_eq!(
            compute_cooldown_until_ms(now, 1, Some(429), None),
            now + 15_000
        );
        assert_eq!(
            compute_cooldown_until_ms(now, 2, Some(502), None),
            now + 30_000
        );
        assert_eq!(
            compute_cooldown_until_ms(now, 3, Some(503), None),
            now + 60_000
        );
        assert_eq!(
            compute_cooldown_until_ms(now, 4, Some(500), None),
            now + 120_000
        );
        assert_eq!(
            compute_cooldown_until_ms(now, 5, Some(500), None),
            now + 300_000
        );
        assert_eq!(
            compute_cooldown_until_ms(now, 99, None, None),
            now + 300_000
        );

        // Respect upstream Retry-After header
        assert_eq!(
            compute_cooldown_until_ms(now, 1, Some(429), Some(45)),
            now + 45_000
        );
        assert_eq!(
            compute_cooldown_until_ms(now, 3, Some(429), Some(90)),
            now + 90_000
        );
    }

    #[test]
    fn upstream_secret_debug_never_leaks_plaintext() {
        let secret = UpstreamSecret::new("sk-proj-super-sensitive-live-key-9999".to_string());
        let dbg = format!("{secret:?}");
        assert_eq!(dbg, "[REDACTED_UPSTREAM_SECRET]");
        assert!(!dbg.contains("sk-proj"));
        assert_eq!(
            secret.expose_secret(),
            "sk-proj-super-sensitive-live-key-9999"
        );
    }
}
