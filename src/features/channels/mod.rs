//! Upstream channels, encrypted key pool, model pricing catalog, and cooldown state machine.
//! Owns the `channels`, `channel_keys`, and `model_pricings` SQLite tables.

mod domain;
mod http;
mod repo;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

pub use domain::ChannelProtocol;
pub(crate) use domain::build_anthropic_endpoint_url;
pub use http::router;
pub use repo::{AvailableModelDto, ChannelDto, ChannelKeyDto, ModelPricingDto};

use sqlx::{SqliteConnection, SqlitePool};

use crate::shared::config::AppConfig;
use crate::shared::db::DbPools;
use crate::shared::error::ApiError;

#[derive(Debug, Default)]
struct ChannelRouterInner {
    tier_cursor: AtomicU64,
    key_cursors: Mutex<HashMap<String, u64>>,
}

#[derive(Clone, Debug, Default)]
pub struct ChannelRouterState {
    inner: Arc<ChannelRouterInner>,
}

impl ChannelRouterState {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(ChannelRouterInner::default()),
        }
    }

    fn next_cursors(&self, channel_ids: &[String]) -> domain::RouteCursors {
        let tier_cursor = self.inner.tier_cursor.fetch_add(1, Ordering::Relaxed);
        let mut guard = match self.inner.key_cursors.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };

        let mut snapshot = HashMap::with_capacity(channel_ids.len());
        for cid in channel_ids {
            let entry = guard.entry(cid.clone()).or_insert(0);
            snapshot.insert(cid.clone(), *entry);
            *entry = entry.wrapping_add(1);
        }

        domain::RouteCursors {
            tier_cursor,
            key_cursors: snapshot,
        }
    }
}

pub(crate) async fn count_healthy_channels(
    reader: &SqlitePool,
    now_ms: i64,
) -> Result<i64, sqlx::Error> {
    repo::count_healthy_channels(reader, now_ms).await
}

pub(crate) async fn list_enabled_models(
    reader: &SqlitePool,
) -> Result<Vec<AvailableModelDto>, sqlx::Error> {
    repo::list_enabled_models(reader).await
}

pub(crate) use repo::UpstreamCandidate;

pub(crate) async fn select_candidates_for_model(
    reader: &SqlitePool,
    master_key: &[u8; 32],
    router_state: &ChannelRouterState,
    logical_model: &str,
    required_protocol: ChannelProtocol,
    now_ms: i64,
    max_attempts: usize,
) -> Result<Vec<UpstreamCandidate>, ApiError> {
    repo::select_candidates_for_model(
        reader,
        master_key,
        router_state,
        logical_model,
        required_protocol,
        now_ms,
        max_attempts,
    )
    .await
}

pub(crate) async fn list_routable_models_for_allowlist(
    reader: &SqlitePool,
    allowed_models: &[String],
) -> Result<Vec<ModelPricingDto>, sqlx::Error> {
    repo::list_routable_models_for_allowlist(reader, allowed_models).await
}

pub(crate) async fn get_model_pricing(
    reader: &SqlitePool,
    model_id: &str,
) -> Result<Option<ModelPricingDto>, sqlx::Error> {
    repo::get_model_pricing(reader, model_id).await
}

pub(crate) async fn record_upstream_key_success_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    repo::record_upstream_key_success_in_tx(conn, key_id, now_ms).await
}

#[cfg(test)]
pub(crate) async fn record_upstream_key_success(
    db: &DbPools,
    key_id: &str,
    now_ms: i64,
) -> Result<(), ApiError> {
    repo::record_upstream_key_success(db, key_id, now_ms).await
}

pub(crate) async fn record_upstream_key_failure_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
    status_code: Option<u16>,
    retry_after_secs: Option<u64>,
    error_summary: &str,
    now_ms: i64,
) -> Result<Option<i64>, sqlx::Error> {
    repo::record_upstream_key_failure_in_tx(
        conn,
        key_id,
        status_code,
        retry_after_secs,
        error_summary,
        now_ms,
    )
    .await
}

pub(crate) async fn record_upstream_key_failure(
    db: &DbPools,
    key_id: &str,
    status_code: Option<u16>,
    retry_after_secs: Option<u64>,
    error_summary: &str,
    now_ms: i64,
) -> Result<Option<i64>, ApiError> {
    repo::record_upstream_key_failure(
        db,
        key_id,
        status_code,
        retry_after_secs,
        error_summary,
        now_ms,
    )
    .await
}

pub(crate) async fn record_upstream_key_diagnostic_error(
    db: &DbPools,
    key_id: &str,
    error_summary: &str,
    now_ms: i64,
) -> Result<(), ApiError> {
    repo::record_upstream_key_diagnostic_error(db, key_id, error_summary, now_ms).await
}

pub async fn ensure_dev_channels_and_pricings(
    config: &AppConfig,
    db: &DbPools,
) -> Result<(), ApiError> {
    repo::ensure_dev_channels_and_pricings(config, db).await
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use crate::shared::config::AppConfig;
    use crate::shared::db::DbPools;

    use super::*;

    #[tokio::test]
    async fn counts_healthy_channels_and_lists_enabled_models_from_owned_tables() {
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();

        sqlx::query(
            "INSERT INTO channels (id, name, base_url, priority, weight, enabled, timeout_ms, created_at_ms, updated_at_ms)
             VALUES ('ch_healthy', 'OpenAI Primary', 'https://api.openai.com/v1', 1, 100, 1, 30000, 10, 10),
                    ('ch_cooled', 'Cooled Pool', 'https://api.openai.com/v1', 2, 100, 1, 30000, 10, 10),
                    ('ch_disabled', 'Disabled Pool', 'https://api.openai.com/v1', 3, 100, 0, 30000, 10, 10),
                    ('ch_empty', 'No Keys Pool', 'https://api.openai.com/v1', 4, 100, 1, 30000, 10, 10)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO channel_keys (id, channel_id, label, key_ciphertext, key_mask, enabled, cooldown_until_ms, created_at_ms)
             VALUES ('ck1', 'ch_healthy', 'k1', X'0102', 'sk-1111...1111', 1, 900, 10),
                    ('ck2', 'ch_cooled', 'k2', X'0102', 'sk-2222...2222', 1, 2000, 10),
                    ('ck3', 'ch_disabled', 'k3', X'0102', 'sk-3333...3333', 1, NULL, 10)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO model_pricings (model_id, display_name, input_nano_per_1m, output_nano_per_1m, enabled, updated_at_ms)
             VALUES ('gpt-4o-mini', 'GPT-4o Mini', 150000000, 600000000, 1, 10),
                    ('legacy-disabled', 'Legacy', 1000000, 2000000, 0, 10)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        assert_eq!(count_healthy_channels(&db.reader, 1000).await.unwrap(), 1);
        assert_eq!(count_healthy_channels(&db.reader, 2500).await.unwrap(), 2);

        let models = list_enabled_models(&db.reader).await.unwrap();
        assert_eq!(
            models,
            vec![AvailableModelDto {
                model_id: "gpt-4o-mini".to_string(),
                display_name: "GPT-4o Mini".to_string(),
                input_nano_per_1m: 150_000_000,
                cached_input_nano_per_1m: None,
                output_nano_per_1m: 600_000_000,
            }]
        );

        let json = serde_json::to_value(&models[0]).unwrap();
        assert_eq!(json["inputNanoPer1m"], 150_000_000);
        assert_eq!(json["outputNanoPer1m"], 600_000_000);

        db.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn dev_seeding_selection_cooldown_failure_and_allowlist_contracts_work_end_to_end() {
        let cfg = AppConfig::parse_from(["pilot-gate", "--dev"]).unwrap();
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();

        // Idempotent dev seeding populates demo pricings and mock:// channel
        ensure_dev_channels_and_pricings(&cfg, &db).await.unwrap();
        ensure_dev_channels_and_pricings(&cfg, &db).await.unwrap();

        let sol_pricing = get_model_pricing(&db.reader, "gpt-6.2-sol")
            .await
            .unwrap()
            .expect("gpt-6.2-sol must be seeded");
        assert!(sol_pricing.enabled);
        assert!(sol_pricing.input_nano_per_1m > 0);
        assert!(
            get_model_pricing(&db.reader, "gpt-6.2-astra")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            get_model_pricing(&db.reader, "claude-opus-5-5")
                .await
                .unwrap()
                .is_some()
        );

        // Allowlist intersection
        let all_routable = list_routable_models_for_allowlist(&db.reader, &[])
            .await
            .unwrap();
        assert!(all_routable.len() >= 3);
        let restricted = list_routable_models_for_allowlist(
            &db.reader,
            &["gpt-6.2-sol".to_string(), "nonexistent-model".to_string()],
        )
        .await
        .unwrap();
        assert_eq!(restricted.len(), 1);
        assert_eq!(restricted[0].model_id, "gpt-6.2-sol");

        // Candidate selection decrypts key into redacted UpstreamSecret
        let router_state = ChannelRouterState::new();
        let now = 1_700_000_000_000_i64;
        let candidates = select_candidates_for_model(
            &db.reader,
            &cfg.master_key,
            &router_state,
            "gpt-6.2-sol",
            ChannelProtocol::Openai,
            now,
            3,
        )
        .await
        .unwrap();
        assert_eq!(candidates.len(), 1);
        assert!(candidates[0].base_url.starts_with("mock://"));
        assert!(!candidates[0].api_key.expose_secret().is_empty());
        assert!(!format!("{:?}", candidates[0]).contains(candidates[0].api_key.expose_secret()));

        // Record failure triggers cooldown so key is excluded until cooldown expires or is reset
        let key_id = candidates[0].channel_key_id.clone();
        let cooldown_until = record_upstream_key_failure(
            &db,
            &key_id,
            Some(429),
            Some(30),
            "Upstream 429 with leaked sk-secret-should-redact",
            now,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(cooldown_until, now + 30_000);

        let during_cooldown = select_candidates_for_model(
            &db.reader,
            &cfg.master_key,
            &router_state,
            "gpt-6.2-sol",
            ChannelProtocol::Openai,
            now + 5_000,
            3,
        )
        .await
        .unwrap();
        assert!(during_cooldown.is_empty());

        // Stored last_error must redact leaked sk-* secret
        let stored_err: String =
            sqlx::query_scalar("SELECT last_error FROM channel_keys WHERE id = ?")
                .bind(&key_id)
                .fetch_one(&db.reader)
                .await
                .unwrap();
        assert!(!stored_err.contains("sk-secret-should-redact"));

        // Recording success clears cooldown immediately
        record_upstream_key_success(&db, &key_id, now + 6_000)
            .await
            .unwrap();
        let after_recovery = select_candidates_for_model(
            &db.reader,
            &cfg.master_key,
            &router_state,
            "gpt-6.2-sol",
            ChannelProtocol::Openai,
            now + 6_000,
            3,
        )
        .await
        .unwrap();
        assert_eq!(after_recovery.len(), 1);

        db.shutdown().await.unwrap();
    }
}
