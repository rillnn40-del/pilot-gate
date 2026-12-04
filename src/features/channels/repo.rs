//! SQLite persistence for `channels`, `channel_keys`, and `model_pricings` (sole table owner).
//!
//! Security & concurrency invariants:
//! - Upstream API keys are encrypted via AES-256-GCM BEFORE opening any `BEGIN IMMEDIATE` writer
//!   transaction; `ChannelDto` and `ChannelKeyDto` queries never read or expose `key_ciphertext`.
//! - `select_candidates_for_model` decrypts only the chosen candidates into redacted `UpstreamSecret`.

use std::collections::{BTreeMap, HashMap, HashSet};

use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};

use super::ChannelRouterState;
use super::domain::{
    self, ChannelProtocol, RoutableChannel, RoutableKeySlot, UpstreamSecret,
    compute_cooldown_until_ms, plan_route_candidates, resolve_upstream_model,
    sanitize_error_summary,
};
use crate::shared::config::AppConfig;
use crate::shared::crypto;
use crate::shared::db::DbPools;
use crate::shared::error::{ApiError, now_ms};

const DEFAULT_SEED_MODELS: &[(&str, &str, i64, Option<i64>, i64)] = &[
    (
        "gpt-6.2-sol",
        "GPT-6.2 Sol",
        2_000_000_000,
        Some(100_000_000),
        10_000_000_000,
    ),
    (
        "gpt-6.2-astra",
        "GPT-6.2 Astra",
        8_000_000_000,
        Some(400_000_000),
        40_000_000_000,
    ),
    (
        "claude-opus-5-5",
        "Claude Opus 5.5",
        4_000_000_000,
        Some(200_000_000),
        20_000_000_000,
    ),
    (
        "claude-sonnet-5-5",
        "Claude Sonnet 5.5",
        2_000_000_000,
        Some(100_000_000),
        10_000_000_000,
    ),
    (
        "claude-haiku-5-5",
        "Claude Haiku 5.5",
        100_000_000,
        Some(10_000_000),
        500_000_000,
    ),
    (
        "deepseek-v4-pro",
        "DeepSeek V4 Pro",
        1_320_000_000,
        Some(44_000_000),
        3_960_000_000,
    ),
    (
        "deepseek-v4-flash",
        "DeepSeek V4 Flash",
        300_000_000,
        Some(6_000_000),
        1_200_000_000,
    ),
    (
        "text-embedding-3-small",
        "Text Embedding 3 Small",
        20_000_000,
        None,
        0,
    ),
];

pub(super) fn default_seed_model_ids() -> Vec<String> {
    DEFAULT_SEED_MODELS
        .iter()
        .map(|&(id, ..)| id.to_string())
        .collect()
}

const DEV_MOCK_CHANNEL_ID: &str = "ch_dev_mock";
const DEV_MOCK_CHANNEL_KEY_ID: &str = "chk_dev_mock_1";
const DEV_MOCK_KEY_SECRET: &str = "sk-mock-dev-deterministic-0001";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AvailableModelDto {
    pub model_id: String,
    pub display_name: String,
    #[serde(rename = "inputNanoPer1m")]
    pub input_nano_per_1m: i64,
    #[serde(default, rename = "cachedInputNanoPer1m")]
    pub cached_input_nano_per_1m: Option<i64>,
    #[serde(rename = "outputNanoPer1m")]
    pub output_nano_per_1m: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelKeyDto {
    pub id: String,
    pub label: String,
    pub key_mask: String,
    pub has_secret: bool,
    pub enabled: bool,
    pub cooldown_until_ms: Option<i64>,
    pub consecutive_failures: i64,
    pub last_error: Option<String>,
    pub last_used_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChannelDto {
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub upstream_protocol: ChannelProtocol,
    pub use_outbound_proxy: bool,
    pub priority: i64,
    pub weight: i64,
    pub enabled: bool,
    pub inject_include_usage: bool,
    pub model_map: BTreeMap<String, String>,
    pub timeout_ms: i64,
    pub version: i64,
    pub keys: Vec<ChannelKeyDto>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelPricingDto {
    pub model_id: String,
    pub display_name: String,
    #[serde(rename = "inputNanoPer1m")]
    pub input_nano_per_1m: i64,
    #[serde(default, rename = "cachedInputNanoPer1m")]
    pub cached_input_nano_per_1m: Option<i64>,
    #[serde(rename = "outputNanoPer1m")]
    pub output_nano_per_1m: i64,
    pub enabled: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UpstreamCandidate {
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
    pub channel_key_id: String,
    pub channel_key_mask: String,
    pub api_key: UpstreamSecret,
}

pub(super) struct ChannelProbeTarget {
    pub base_url: String,
    pub upstream_protocol: ChannelProtocol,
    pub use_outbound_proxy: bool,
    pub tested_key_mask: String,
    pub secret: UpstreamSecret,
}

pub(super) struct PreparedNewKey {
    pub label: String,
    pub key_ciphertext: Vec<u8>,
    pub key_mask: String,
}

pub(super) struct CreateChannelParams {
    pub name: String,
    pub base_url: String,
    pub upstream_protocol: ChannelProtocol,
    pub use_outbound_proxy: bool,
    pub priority: i64,
    pub weight: i64,
    pub enabled: bool,
    pub inject_include_usage: bool,
    pub model_map: BTreeMap<String, String>,
    pub timeout_ms: i64,
    pub initial_keys: Vec<PreparedNewKey>,
}

pub(super) struct UpdateChannelParams {
    pub expected_version: i64,
    pub name: Option<String>,
    pub base_url: Option<String>,
    pub upstream_protocol: Option<ChannelProtocol>,
    pub use_outbound_proxy: Option<bool>,
    pub priority: Option<i64>,
    pub weight: Option<i64>,
    pub enabled: Option<bool>,
    pub inject_include_usage: Option<bool>,
    pub model_map: Option<BTreeMap<String, String>>,
    pub timeout_ms: Option<i64>,
}

pub(super) struct UpdateChannelKeyParams {
    pub enabled: Option<bool>,
    pub label: Option<String>,
    pub new_secret: Option<(Vec<u8>, String)>,
}

fn generate_entity_id(prefix: &str) -> String {
    let mut bytes = [0_u8; 12];
    rand::rng().fill(&mut bytes);
    format!("{prefix}_{}", hex::encode(bytes))
}

fn parse_model_map_json(raw: &str) -> BTreeMap<String, String> {
    serde_json::from_str::<BTreeMap<String, String>>(raw).unwrap_or_default()
}

fn encode_model_map_json(map: &BTreeMap<String, String>) -> Result<String, ApiError> {
    serde_json::to_string(map).map_err(|_| ApiError::internal("failed to serialize modelMap"))
}

fn map_channel_key_row(row: &sqlx::sqlite::SqliteRow) -> Result<ChannelKeyDto, sqlx::Error> {
    let enabled_int: i64 = row.try_get("enabled")?;
    Ok(ChannelKeyDto {
        id: row.try_get("id")?,
        label: row.try_get("label")?,
        key_mask: row.try_get("key_mask")?,
        has_secret: true,
        enabled: enabled_int != 0,
        cooldown_until_ms: row.try_get("cooldown_until_ms")?,
        consecutive_failures: row.try_get("consecutive_failures")?,
        last_error: row.try_get("last_error")?,
        last_used_at_ms: row.try_get("last_used_at_ms")?,
        created_at_ms: row.try_get("created_at_ms")?,
    })
}

fn map_pricing_row(row: &sqlx::sqlite::SqliteRow) -> Result<ModelPricingDto, sqlx::Error> {
    let enabled_int: i64 = row.try_get("enabled")?;
    Ok(ModelPricingDto {
        model_id: row.try_get("model_id")?,
        display_name: row.try_get("display_name")?,
        input_nano_per_1m: row.try_get("input_nano_per_1m")?,
        cached_input_nano_per_1m: row.try_get("cached_input_nano_per_1m")?,
        output_nano_per_1m: row.try_get("output_nano_per_1m")?,
        enabled: enabled_int != 0,
        updated_at_ms: row.try_get("updated_at_ms")?,
    })
}

async fn load_channel_in_conn(
    conn: &mut SqliteConnection,
    channel_id: &str,
) -> Result<Option<ChannelDto>, ApiError> {
    let maybe_ch = sqlx::query(
        "SELECT id, name, base_url, upstream_protocol, use_outbound_proxy, priority, weight, enabled, inject_include_usage, model_map_json, timeout_ms, version, created_at_ms, updated_at_ms
         FROM channels
         WHERE id = ?",
    )
    .bind(channel_id)
    .fetch_optional(&mut *conn)
    .await?;

    let Some(ch_row) = maybe_ch else {
        return Ok(None);
    };

    let key_rows = sqlx::query(
        "SELECT id, label, key_mask, enabled, cooldown_until_ms, consecutive_failures, last_error, last_used_at_ms, created_at_ms
         FROM channel_keys
         WHERE channel_id = ?
         ORDER BY created_at_ms ASC, id ASC",
    )
    .bind(channel_id)
    .fetch_all(&mut *conn)
    .await?;

    let mut keys = Vec::with_capacity(key_rows.len());
    for kr in &key_rows {
        keys.push(map_channel_key_row(kr)?);
    }

    let enabled_int: i64 = ch_row.try_get("enabled")?;
    let inject_int: i64 = ch_row.try_get("inject_include_usage")?;
    let use_proxy_int: i64 = ch_row.try_get("use_outbound_proxy")?;
    let proto_raw: String = ch_row.try_get("upstream_protocol")?;
    let upstream_protocol = ChannelProtocol::parse(&proto_raw).unwrap_or_default();
    let model_map_json: String = ch_row.try_get("model_map_json")?;
    Ok(Some(ChannelDto {
        id: ch_row.try_get("id")?,
        name: ch_row.try_get("name")?,
        base_url: ch_row.try_get("base_url")?,
        upstream_protocol,
        use_outbound_proxy: use_proxy_int != 0,
        priority: ch_row.try_get("priority")?,
        weight: ch_row.try_get("weight")?,
        enabled: enabled_int != 0,
        inject_include_usage: inject_int != 0,
        model_map: parse_model_map_json(&model_map_json),
        timeout_ms: ch_row.try_get("timeout_ms")?,
        version: ch_row.try_get("version")?,
        keys,
        created_at_ms: ch_row.try_get("created_at_ms")?,
        updated_at_ms: ch_row.try_get("updated_at_ms")?,
    }))
}

pub(super) async fn list_channels(reader: &SqlitePool) -> Result<Vec<ChannelDto>, ApiError> {
    let ch_rows = sqlx::query(
        "SELECT id, name, base_url, upstream_protocol, use_outbound_proxy, priority, weight, enabled, inject_include_usage, model_map_json, timeout_ms, version, created_at_ms, updated_at_ms
         FROM channels
         ORDER BY priority ASC, created_at_ms ASC, id ASC",
    )
    .fetch_all(reader)
    .await?;

    if ch_rows.is_empty() {
        return Ok(Vec::new());
    }

    let key_rows = sqlx::query(
        "SELECT id, channel_id, label, key_mask, enabled, cooldown_until_ms, consecutive_failures, last_error, last_used_at_ms, created_at_ms
         FROM channel_keys
         ORDER BY created_at_ms ASC, id ASC",
    )
    .fetch_all(reader)
    .await?;

    let mut keys_by_channel: HashMap<String, Vec<ChannelKeyDto>> = HashMap::new();
    for kr in &key_rows {
        let cid: String = kr.try_get("channel_id")?;
        keys_by_channel
            .entry(cid)
            .or_default()
            .push(map_channel_key_row(kr)?);
    }

    let mut out = Vec::with_capacity(ch_rows.len());
    for ch_row in &ch_rows {
        let id: String = ch_row.try_get("id")?;
        let enabled_int: i64 = ch_row.try_get("enabled")?;
        let inject_int: i64 = ch_row.try_get("inject_include_usage")?;
        let use_proxy_int: i64 = ch_row.try_get("use_outbound_proxy")?;
        let proto_raw: String = ch_row.try_get("upstream_protocol")?;
        let upstream_protocol = ChannelProtocol::parse(&proto_raw).unwrap_or_default();
        let model_map_json: String = ch_row.try_get("model_map_json")?;
        let keys = keys_by_channel.remove(&id).unwrap_or_default();
        out.push(ChannelDto {
            id,
            name: ch_row.try_get("name")?,
            base_url: ch_row.try_get("base_url")?,
            upstream_protocol,
            use_outbound_proxy: use_proxy_int != 0,
            priority: ch_row.try_get("priority")?,
            weight: ch_row.try_get("weight")?,
            enabled: enabled_int != 0,
            inject_include_usage: inject_int != 0,
            model_map: parse_model_map_json(&model_map_json),
            timeout_ms: ch_row.try_get("timeout_ms")?,
            version: ch_row.try_get("version")?,
            keys,
            created_at_ms: ch_row.try_get("created_at_ms")?,
            updated_at_ms: ch_row.try_get("updated_at_ms")?,
        });
    }
    Ok(out)
}

pub(super) async fn create_channel(
    db: &DbPools,
    params: CreateChannelParams,
    now_ms: i64,
) -> Result<ChannelDto, ApiError> {
    let channel_id = generate_entity_id("ch");
    let model_map_json = encode_model_map_json(&params.model_map)?;
    let enabled_int = i64::from(params.enabled);
    let inject_int = i64::from(params.inject_include_usage);
    let use_proxy_int = i64::from(params.use_outbound_proxy);

    let mut tx = db.begin_immediate().await?;
    sqlx::query(
        "INSERT INTO channels (id, name, base_url, upstream_protocol, use_outbound_proxy, priority, weight, enabled, inject_include_usage, model_map_json, timeout_ms, version, created_at_ms, updated_at_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, ?, ?)",
    )
    .bind(&channel_id)
    .bind(&params.name)
    .bind(&params.base_url)
    .bind(params.upstream_protocol.as_str())
    .bind(use_proxy_int)
    .bind(params.priority)
    .bind(params.weight)
    .bind(enabled_int)
    .bind(inject_int)
    .bind(&model_map_json)
    .bind(params.timeout_ms)
    .bind(now_ms)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    let mut key_dtos = Vec::with_capacity(params.initial_keys.len());
    for ik in params.initial_keys {
        let key_id = generate_entity_id("chk");
        sqlx::query(
            "INSERT INTO channel_keys (id, channel_id, label, key_ciphertext, key_mask, enabled, created_at_ms)
             VALUES (?, ?, ?, ?, ?, 1, ?)",
        )
        .bind(&key_id)
        .bind(&channel_id)
        .bind(&ik.label)
        .bind(&ik.key_ciphertext)
        .bind(&ik.key_mask)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;

        key_dtos.push(ChannelKeyDto {
            id: key_id,
            label: ik.label,
            key_mask: ik.key_mask,
            has_secret: true,
            enabled: true,
            cooldown_until_ms: None,
            consecutive_failures: 0,
            last_error: None,
            last_used_at_ms: None,
            created_at_ms: now_ms,
        });
    }

    tx.commit().await?;

    Ok(ChannelDto {
        id: channel_id,
        name: params.name,
        base_url: params.base_url,
        upstream_protocol: params.upstream_protocol,
        use_outbound_proxy: params.use_outbound_proxy,
        priority: params.priority,
        weight: params.weight,
        enabled: params.enabled,
        inject_include_usage: params.inject_include_usage,
        model_map: params.model_map,
        timeout_ms: params.timeout_ms,
        version: 1,
        keys: key_dtos,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    })
}

pub(super) async fn update_channel(
    db: &DbPools,
    channel_id: &str,
    params: UpdateChannelParams,
    now_ms: i64,
) -> Result<ChannelDto, ApiError> {
    let mut tx = db.begin_immediate().await?;

    let Some(existing) = load_channel_in_conn(&mut tx, channel_id).await? else {
        return Err(ApiError::not_found("upstream channel not found"));
    };

    if existing.version != params.expected_version {
        return Err(ApiError::conflict_stale_version(
            "channel configuration was updated by another session; refresh and review before saving",
        ));
    }

    let next_name = params.name.unwrap_or(existing.name);
    let next_base_url = params.base_url.unwrap_or(existing.base_url);
    let next_protocol = params
        .upstream_protocol
        .unwrap_or(existing.upstream_protocol);
    let next_use_proxy = params
        .use_outbound_proxy
        .unwrap_or(existing.use_outbound_proxy);
    let next_priority = params.priority.unwrap_or(existing.priority);
    let next_weight = params.weight.unwrap_or(existing.weight);
    let next_enabled = params.enabled.unwrap_or(existing.enabled);
    let next_inject_include_usage = params
        .inject_include_usage
        .unwrap_or(existing.inject_include_usage);
    let next_model_map = params.model_map.unwrap_or(existing.model_map);
    let next_timeout_ms = params.timeout_ms.unwrap_or(existing.timeout_ms);
    let next_model_map_json = encode_model_map_json(&next_model_map)?;
    let next_version = existing.version.saturating_add(1);

    let res = sqlx::query(
        "UPDATE channels
         SET name = ?, base_url = ?, upstream_protocol = ?, use_outbound_proxy = ?, priority = ?, weight = ?, enabled = ?, inject_include_usage = ?, model_map_json = ?, timeout_ms = ?, version = ?, updated_at_ms = ?
         WHERE id = ? AND version = ?",
    )
    .bind(&next_name)
    .bind(&next_base_url)
    .bind(next_protocol.as_str())
    .bind(i64::from(next_use_proxy))
    .bind(next_priority)
    .bind(next_weight)
    .bind(i64::from(next_enabled))
    .bind(i64::from(next_inject_include_usage))
    .bind(&next_model_map_json)
    .bind(next_timeout_ms)
    .bind(next_version)
    .bind(now_ms)
    .bind(channel_id)
    .bind(params.expected_version)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::conflict_stale_version(
            "channel configuration was updated concurrently",
        ));
    }

    tx.commit().await?;

    Ok(ChannelDto {
        id: existing.id,
        name: next_name,
        base_url: next_base_url,
        upstream_protocol: next_protocol,
        use_outbound_proxy: next_use_proxy,
        priority: next_priority,
        weight: next_weight,
        enabled: next_enabled,
        inject_include_usage: next_inject_include_usage,
        model_map: next_model_map,
        timeout_ms: next_timeout_ms,
        version: next_version,
        keys: existing.keys,
        created_at_ms: existing.created_at_ms,
        updated_at_ms: now_ms,
    })
}

pub(super) async fn delete_channel(db: &DbPools, channel_id: &str) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query("DELETE FROM channels WHERE id = ?")
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("upstream channel not found"));
    }
    tx.commit().await?;
    Ok(())
}

pub(super) async fn add_channel_key(
    db: &DbPools,
    channel_id: &str,
    prepared: PreparedNewKey,
    now_ms: i64,
) -> Result<ChannelKeyDto, ApiError> {
    let mut tx = db.begin_immediate().await?;

    let ch_exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM channels WHERE id = ?)")
        .bind(channel_id)
        .fetch_one(&mut *tx)
        .await?;
    if ch_exists == 0 {
        return Err(ApiError::not_found("upstream channel not found"));
    }

    let key_id = generate_entity_id("chk");
    sqlx::query(
        "INSERT INTO channel_keys (id, channel_id, label, key_ciphertext, key_mask, enabled, created_at_ms)
         VALUES (?, ?, ?, ?, ?, 1, ?)",
    )
    .bind(&key_id)
    .bind(channel_id)
    .bind(&prepared.label)
    .bind(&prepared.key_ciphertext)
    .bind(&prepared.key_mask)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    sqlx::query("UPDATE channels SET updated_at_ms = ? WHERE id = ?")
        .bind(now_ms)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(ChannelKeyDto {
        id: key_id,
        label: prepared.label,
        key_mask: prepared.key_mask,
        has_secret: true,
        enabled: true,
        cooldown_until_ms: None,
        consecutive_failures: 0,
        last_error: None,
        last_used_at_ms: None,
        created_at_ms: now_ms,
    })
}

pub(super) async fn update_channel_key(
    db: &DbPools,
    channel_id: &str,
    key_id: &str,
    params: UpdateChannelKeyParams,
    now_ms: i64,
) -> Result<ChannelKeyDto, ApiError> {
    let mut tx = db.begin_immediate().await?;

    let maybe_row = sqlx::query(
        "SELECT id, label, key_mask, enabled, cooldown_until_ms, consecutive_failures, last_error, last_used_at_ms, created_at_ms
         FROM channel_keys
         WHERE id = ? AND channel_id = ?",
    )
    .bind(key_id)
    .bind(channel_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = maybe_row else {
        return Err(ApiError::not_found("channel key not found"));
    };

    let current = map_channel_key_row(&row)?;
    let next_enabled = params.enabled.unwrap_or(current.enabled);
    let next_label = params.label.unwrap_or(current.label);

    let next_mask = if let Some((new_ciphertext, new_mask)) = params.new_secret {
        sqlx::query(
            "UPDATE channel_keys
             SET enabled = ?, label = ?, key_ciphertext = ?, key_mask = ?
             WHERE id = ? AND channel_id = ?",
        )
        .bind(i64::from(next_enabled))
        .bind(&next_label)
        .bind(&new_ciphertext)
        .bind(&new_mask)
        .bind(key_id)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;
        new_mask
    } else {
        sqlx::query(
            "UPDATE channel_keys
             SET enabled = ?, label = ?
             WHERE id = ? AND channel_id = ?",
        )
        .bind(i64::from(next_enabled))
        .bind(&next_label)
        .bind(key_id)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;
        current.key_mask
    };

    sqlx::query("UPDATE channels SET updated_at_ms = ? WHERE id = ?")
        .bind(now_ms)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;

    Ok(ChannelKeyDto {
        id: current.id,
        label: next_label,
        key_mask: next_mask,
        has_secret: true,
        enabled: next_enabled,
        cooldown_until_ms: current.cooldown_until_ms,
        consecutive_failures: current.consecutive_failures,
        last_error: current.last_error,
        last_used_at_ms: current.last_used_at_ms,
        created_at_ms: current.created_at_ms,
    })
}

pub(super) async fn clear_channel_key_cooldown(
    db: &DbPools,
    channel_id: &str,
    key_id: &str,
    now_ms: i64,
) -> Result<ChannelKeyDto, ApiError> {
    let mut tx = db.begin_immediate().await?;

    let res = sqlx::query(
        "UPDATE channel_keys
         SET cooldown_until_ms = NULL, consecutive_failures = 0, last_error = NULL
         WHERE id = ? AND channel_id = ?",
    )
    .bind(key_id)
    .bind(channel_id)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("channel key not found"));
    }

    sqlx::query("UPDATE channels SET updated_at_ms = ? WHERE id = ?")
        .bind(now_ms)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;

    let row = sqlx::query(
        "SELECT id, label, key_mask, enabled, cooldown_until_ms, consecutive_failures, last_error, last_used_at_ms, created_at_ms
         FROM channel_keys
         WHERE id = ? AND channel_id = ?",
    )
    .bind(key_id)
    .bind(channel_id)
    .fetch_one(&mut *tx)
    .await?;

    let dto = map_channel_key_row(&row)?;
    tx.commit().await?;
    Ok(dto)
}

pub(super) async fn delete_channel_key(
    db: &DbPools,
    channel_id: &str,
    key_id: &str,
    now_ms: i64,
) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;

    let res = sqlx::query("DELETE FROM channel_keys WHERE id = ? AND channel_id = ?")
        .bind(key_id)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("channel key not found"));
    }

    sqlx::query("UPDATE channels SET updated_at_ms = ? WHERE id = ?")
        .bind(now_ms)
        .bind(channel_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

pub(super) async fn list_pricings(reader: &SqlitePool) -> Result<Vec<ModelPricingDto>, ApiError> {
    let rows = sqlx::query(
        "SELECT model_id, display_name, input_nano_per_1m, cached_input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms
         FROM model_pricings
         ORDER BY model_id ASC",
    )
    .fetch_all(reader)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in &rows {
        out.push(map_pricing_row(row)?);
    }
    Ok(out)
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn upsert_pricing(
    db: &DbPools,
    model_id: &str,
    display_name: &str,
    input_nano_per_1m: i64,
    cached_input_nano_per_1m: Option<i64>,
    output_nano_per_1m: i64,
    enabled: bool,
    now_ms: i64,
) -> Result<ModelPricingDto, ApiError> {
    let mut tx = db.begin_immediate().await?;

    sqlx::query(
        "INSERT INTO model_pricings (model_id, display_name, input_nano_per_1m, cached_input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(model_id) DO UPDATE SET
             display_name = excluded.display_name,
             input_nano_per_1m = excluded.input_nano_per_1m,
             cached_input_nano_per_1m = excluded.cached_input_nano_per_1m,
             output_nano_per_1m = excluded.output_nano_per_1m,
             enabled = excluded.enabled,
             updated_at_ms = excluded.updated_at_ms",
    )
    .bind(model_id)
    .bind(display_name)
    .bind(input_nano_per_1m)
    .bind(cached_input_nano_per_1m)
    .bind(output_nano_per_1m)
    .bind(i64::from(enabled))
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(ModelPricingDto {
        model_id: model_id.to_string(),
        display_name: display_name.to_string(),
        input_nano_per_1m,
        cached_input_nano_per_1m,
        output_nano_per_1m,
        enabled,
        updated_at_ms: now_ms,
    })
}

pub(super) async fn delete_pricing(db: &DbPools, model_id: &str) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query("DELETE FROM model_pricings WHERE model_id = ?")
        .bind(model_id)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("model pricing not found"));
    }
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn count_healthy_channels(
    reader: &SqlitePool,
    now_ms: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM channels c
         WHERE c.enabled = 1
           AND EXISTS (
               SELECT 1
               FROM channel_keys ck
               WHERE ck.channel_id = c.id
                 AND ck.enabled = 1
                 AND (ck.cooldown_until_ms IS NULL OR ck.cooldown_until_ms <= ?)
           )",
    )
    .bind(now_ms)
    .fetch_one(reader)
    .await
}

pub(crate) async fn list_enabled_models(
    reader: &SqlitePool,
) -> Result<Vec<AvailableModelDto>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT model_id, display_name, input_nano_per_1m, cached_input_nano_per_1m, output_nano_per_1m
         FROM model_pricings
         WHERE enabled = 1
         ORDER BY model_id ASC",
    )
    .fetch_all(reader)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(AvailableModelDto {
            model_id: row.try_get("model_id")?,
            display_name: row.try_get("display_name")?,
            input_nano_per_1m: row.try_get("input_nano_per_1m")?,
            cached_input_nano_per_1m: row.try_get("cached_input_nano_per_1m")?,
            output_nano_per_1m: row.try_get("output_nano_per_1m")?,
        });
    }
    Ok(out)
}

pub(crate) async fn select_candidates_for_model(
    reader: &SqlitePool,
    master_key: &[u8; 32],
    router_state: &ChannelRouterState,
    logical_model: &str,
    required_protocol: ChannelProtocol,
    now_ms: i64,
    max_attempts: usize,
) -> Result<Vec<UpstreamCandidate>, ApiError> {
    let trimmed_model = logical_model.trim();
    if max_attempts == 0 || trimmed_model.is_empty() {
        return Ok(Vec::new());
    }

    let ch_rows = sqlx::query(
        "SELECT id, name, base_url, upstream_protocol, use_outbound_proxy, priority, weight, inject_include_usage, model_map_json, timeout_ms
         FROM channels
         WHERE enabled = 1
           AND upstream_protocol = ?
         ORDER BY priority ASC, created_at_ms ASC, id ASC",
    )
    .bind(required_protocol.as_str())
    .fetch_all(reader)
    .await?;

    if ch_rows.is_empty() {
        return Ok(Vec::new());
    }

    let key_rows = sqlx::query(
        "SELECT id, channel_id, key_ciphertext, key_mask
         FROM channel_keys
         WHERE enabled = 1
           AND (cooldown_until_ms IS NULL OR cooldown_until_ms <= ?)
         ORDER BY created_at_ms ASC, id ASC",
    )
    .bind(now_ms)
    .fetch_all(reader)
    .await?;

    let mut keys_by_channel: HashMap<String, Vec<RoutableKeySlot>> = HashMap::new();
    for kr in &key_rows {
        let cid: String = kr.try_get("channel_id")?;
        keys_by_channel
            .entry(cid)
            .or_default()
            .push(RoutableKeySlot {
                id: kr.try_get("id")?,
                key_mask: kr.try_get("key_mask")?,
                key_ciphertext: kr.try_get("key_ciphertext")?,
            });
    }

    let mut routable_channels = Vec::new();
    let mut matching_channel_ids = Vec::new();
    for ch_row in &ch_rows {
        let id: String = ch_row.try_get("id")?;
        let model_map_json: String = ch_row.try_get("model_map_json")?;
        let model_map = parse_model_map_json(&model_map_json);
        let Some(upstream_model) = resolve_upstream_model(&model_map, trimmed_model) else {
            continue;
        };
        let healthy_keys = keys_by_channel.remove(&id).unwrap_or_default();
        if healthy_keys.is_empty() {
            continue;
        }
        matching_channel_ids.push(id.clone());
        let inject_int: i64 = ch_row.try_get("inject_include_usage")?;
        let use_proxy_int: i64 = ch_row.try_get("use_outbound_proxy")?;
        let proto_raw: String = ch_row.try_get("upstream_protocol")?;
        let upstream_protocol = ChannelProtocol::parse(&proto_raw).unwrap_or_default();
        routable_channels.push(RoutableChannel {
            id,
            name: ch_row.try_get("name")?,
            base_url: ch_row.try_get("base_url")?,
            upstream_protocol,
            use_outbound_proxy: use_proxy_int != 0,
            priority: ch_row.try_get("priority")?,
            weight: ch_row.try_get("weight")?,
            timeout_ms: ch_row.try_get("timeout_ms")?,
            inject_include_usage: inject_int != 0,
            upstream_model,
            healthy_keys,
        });
    }

    if routable_channels.is_empty() {
        return Ok(Vec::new());
    }

    let cursors = router_state.next_cursors(&matching_channel_ids);
    let selected = plan_route_candidates(&routable_channels, &cursors, max_attempts);

    let mut candidates = Vec::with_capacity(selected.len());
    for slot in selected {
        let plaintext = crypto::decrypt_secret(master_key, &slot.key_ciphertext).map_err(|_| {
            tracing::error!(
                channel_id = %slot.channel_id,
                channel_key_id = %slot.key_id,
                "failed to decrypt upstream channel key ciphertext"
            );
            ApiError::internal("failed to decrypt upstream channel key")
        })?;
        candidates.push(UpstreamCandidate {
            channel_id: slot.channel_id,
            channel_name: slot.channel_name,
            base_url: slot.base_url,
            upstream_protocol: slot.upstream_protocol,
            use_outbound_proxy: slot.use_outbound_proxy,
            priority: slot.priority,
            weight: slot.weight,
            timeout_ms: slot.timeout_ms,
            inject_include_usage: slot.inject_include_usage,
            upstream_model: slot.upstream_model,
            channel_key_id: slot.key_id,
            channel_key_mask: slot.key_mask,
            api_key: UpstreamSecret::new(plaintext),
        });
    }

    Ok(candidates)
}

pub(crate) async fn list_routable_models_for_allowlist(
    reader: &SqlitePool,
    allowed_models: &[String],
) -> Result<Vec<ModelPricingDto>, sqlx::Error> {
    let pricing_rows = sqlx::query(
        "SELECT model_id, display_name, input_nano_per_1m, cached_input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms
         FROM model_pricings
         WHERE enabled = 1
         ORDER BY model_id ASC",
    )
    .fetch_all(reader)
    .await?;

    if pricing_rows.is_empty() {
        return Ok(Vec::new());
    }

    let ch_rows = sqlx::query(
        "SELECT c.model_map_json
         FROM channels c
         WHERE c.enabled = 1
           AND EXISTS (
               SELECT 1
               FROM channel_keys ck
               WHERE ck.channel_id = c.id
                 AND ck.enabled = 1
           )",
    )
    .fetch_all(reader)
    .await?;

    if ch_rows.is_empty() {
        return Ok(Vec::new());
    }

    let channel_maps: Vec<BTreeMap<String, String>> = ch_rows
        .iter()
        .filter_map(|r| r.try_get::<String, _>("model_map_json").ok())
        .map(|raw| parse_model_map_json(&raw))
        .collect();

    let allow_set: Option<HashSet<&str>> = if allowed_models.is_empty() {
        None
    } else {
        Some(allowed_models.iter().map(String::as_str).collect())
    };

    let mut out = Vec::new();
    for row in &pricing_rows {
        let dto = map_pricing_row(row)?;
        if let Some(ref set) = allow_set
            && !set.contains(dto.model_id.as_str())
        {
            continue;
        }
        let supported_by_any_channel = channel_maps
            .iter()
            .any(|mm| domain::resolve_upstream_model(mm, &dto.model_id).is_some());
        if supported_by_any_channel {
            out.push(dto);
        }
    }

    Ok(out)
}

pub(crate) async fn get_model_pricing(
    reader: &SqlitePool,
    model_id: &str,
) -> Result<Option<ModelPricingDto>, sqlx::Error> {
    let maybe_row = sqlx::query(
        "SELECT model_id, display_name, input_nano_per_1m, cached_input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms
         FROM model_pricings
         WHERE model_id = ?",
    )
    .bind(model_id.trim())
    .fetch_optional(reader)
    .await?;

    match maybe_row {
        Some(row) => Ok(Some(map_pricing_row(&row)?)),
        None => Ok(None),
    }
}

pub(crate) async fn record_upstream_key_success_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE channel_keys
         SET cooldown_until_ms = NULL,
             consecutive_failures = 0,
             last_error = NULL,
             last_used_at_ms = ?
         WHERE id = ?",
    )
    .bind(now_ms)
    .bind(key_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

#[cfg(test)]
pub(crate) async fn record_upstream_key_success(
    db: &DbPools,
    key_id: &str,
    now_ms: i64,
) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;
    record_upstream_key_success_in_tx(&mut tx, key_id, now_ms).await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn record_upstream_key_failure_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
    status_code: Option<u16>,
    retry_after_secs: Option<u64>,
    error_summary: &str,
    now_ms: i64,
) -> Result<Option<i64>, sqlx::Error> {
    let sanitized_err = sanitize_error_summary(error_summary);
    let maybe_prev: Option<i64> =
        sqlx::query_scalar("SELECT consecutive_failures FROM channel_keys WHERE id = ?")
            .bind(key_id)
            .fetch_optional(&mut *conn)
            .await?;

    let Some(prev_failures) = maybe_prev else {
        return Ok(None);
    };

    let next_failures = prev_failures.saturating_add(1);
    let cooldown_until_ms =
        compute_cooldown_until_ms(now_ms, next_failures, status_code, retry_after_secs);

    sqlx::query(
        "UPDATE channel_keys
         SET cooldown_until_ms = ?,
             consecutive_failures = ?,
             last_error = ?,
             last_used_at_ms = ?
         WHERE id = ?",
    )
    .bind(cooldown_until_ms)
    .bind(next_failures)
    .bind(&sanitized_err)
    .bind(now_ms)
    .bind(key_id)
    .execute(&mut *conn)
    .await?;

    Ok(Some(cooldown_until_ms))
}

pub(crate) async fn record_upstream_key_failure(
    db: &DbPools,
    key_id: &str,
    status_code: Option<u16>,
    retry_after_secs: Option<u64>,
    error_summary: &str,
    now_ms: i64,
) -> Result<Option<i64>, ApiError> {
    let mut tx = db.begin_immediate().await?;
    let cooldown_until_ms = record_upstream_key_failure_in_tx(
        &mut tx,
        key_id,
        status_code,
        retry_after_secs,
        error_summary,
        now_ms,
    )
    .await?;
    tx.commit().await?;
    Ok(cooldown_until_ms)
}

pub(crate) async fn record_upstream_key_diagnostic_error(
    db: &DbPools,
    key_id: &str,
    error_summary: &str,
    now_ms: i64,
) -> Result<(), ApiError> {
    let sanitized_err = sanitize_error_summary(error_summary);
    let mut tx = db.begin_immediate().await?;
    sqlx::query(
        "UPDATE channel_keys
         SET last_error = ?,
             last_used_at_ms = ?
         WHERE id = ?",
    )
    .bind(&sanitized_err)
    .bind(now_ms)
    .bind(key_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn ensure_dev_channels_and_pricings(
    config: &AppConfig,
    db: &DbPools,
) -> Result<(), ApiError> {
    let now = now_ms();

    // Encrypt mock secret BEFORE opening BEGIN IMMEDIATE writer transaction
    let maybe_mock_key = if config.dev {
        let ciphertext = crypto::encrypt_secret(&config.master_key, DEV_MOCK_KEY_SECRET)
            .map_err(|_| ApiError::internal("failed to encrypt dev mock channel key"))?;
        let mask = crypto::mask_secret(DEV_MOCK_KEY_SECRET);
        Some((ciphertext, mask))
    } else {
        None
    };

    let mut tx = db.begin_immediate().await?;

    let existing_pricings: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM model_pricings")
        .fetch_one(&mut *tx)
        .await?;
    if existing_pricings == 0 {
        for &(model_id, display_name, input_nano, cached_nano, output_nano) in DEFAULT_SEED_MODELS {
            sqlx::query(
                "INSERT OR IGNORE INTO model_pricings (model_id, display_name, input_nano_per_1m, cached_input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms)
                 VALUES (?, ?, ?, ?, ?, 1, ?)",
            )
            .bind(model_id)
            .bind(display_name)
            .bind(input_nano)
            .bind(cached_nano)
            .bind(output_nano)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
    }

    if let Some((ciphertext, mask)) = maybe_mock_key {
        let existing_channels: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM channels")
            .fetch_one(&mut *tx)
            .await?;
        if existing_channels == 0 {
            sqlx::query(
                "INSERT OR IGNORE INTO channels (id, name, base_url, priority, weight, enabled, model_map_json, timeout_ms, version, created_at_ms, updated_at_ms)
                 VALUES (?, 'Local Mock Upstream', 'mock://deterministic', 1, 100, 1, '{}', 15000, 1, ?, ?)",
            )
            .bind(DEV_MOCK_CHANNEL_ID)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;

            sqlx::query(
                "INSERT OR IGNORE INTO channel_keys (id, channel_id, label, key_ciphertext, key_mask, enabled, created_at_ms)
                 VALUES (?, ?, 'Dev Mock Key #1', ?, ?, 1, ?)",
            )
            .bind(DEV_MOCK_CHANNEL_KEY_ID)
            .bind(DEV_MOCK_CHANNEL_ID)
            .bind(&ciphertext)
            .bind(&mask)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
    }

    tx.commit().await?;
    Ok(())
}

pub(super) async fn load_channel_probe_target(
    reader: &SqlitePool,
    master_key: &[u8; 32],
    channel_id: &str,
    requested_key_id: Option<&str>,
) -> Result<ChannelProbeTarget, ApiError> {
    let maybe_ch = sqlx::query(
        "SELECT base_url, upstream_protocol, use_outbound_proxy
         FROM channels
         WHERE id = ?",
    )
    .bind(channel_id)
    .fetch_optional(reader)
    .await?;

    let Some(ch_row) = maybe_ch else {
        return Err(ApiError::not_found("upstream channel not found"));
    };

    let base_url: String = ch_row.try_get("base_url")?;
    let proto_raw: String = ch_row.try_get("upstream_protocol")?;
    let upstream_protocol = ChannelProtocol::parse(&proto_raw).unwrap_or_default();
    let use_proxy_int: i64 = ch_row.try_get("use_outbound_proxy")?;

    let key_row = if let Some(kid) = requested_key_id.map(str::trim).filter(|s| !s.is_empty()) {
        let maybe_key = sqlx::query(
            "SELECT key_ciphertext, key_mask
             FROM channel_keys
             WHERE channel_id = ? AND id = ?",
        )
        .bind(channel_id)
        .bind(kid)
        .fetch_optional(reader)
        .await?;
        maybe_key.ok_or_else(|| ApiError::not_found("channel key not found"))?
    } else {
        let maybe_key = sqlx::query(
            "SELECT key_ciphertext, key_mask
             FROM channel_keys
             WHERE channel_id = ? AND enabled = 1
             ORDER BY created_at_ms ASC, id ASC
             LIMIT 1",
        )
        .bind(channel_id)
        .fetch_optional(reader)
        .await?;
        maybe_key.ok_or_else(|| {
            ApiError::validation_failed("该渠道暂无已启用的密钥，请先添加或启用至少一把密钥")
        })?
    };

    let key_ciphertext: Vec<u8> = key_row.try_get("key_ciphertext")?;
    let tested_key_mask: String = key_row.try_get("key_mask")?;
    let plaintext = crypto::decrypt_secret(master_key, &key_ciphertext)
        .map_err(|_| ApiError::internal("failed to decrypt upstream channel key"))?;

    Ok(ChannelProbeTarget {
        base_url,
        upstream_protocol,
        use_outbound_proxy: use_proxy_int != 0,
        tested_key_mask,
        secret: UpstreamSecret::new(plaintext),
    })
}
