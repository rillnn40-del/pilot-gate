use std::collections::HashMap;

use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sqlx::sqlite::SqliteRow;
use sqlx::{Row, SqliteConnection, SqlitePool};

use super::domain::validate_expires_at_ms;
use crate::shared::crypto;
use crate::shared::db::DbPools;
use crate::shared::error::{ApiError, OpenAiError};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct VirtualKeyDto {
    pub id: String,
    pub name: String,
    pub key_mask: String,
    pub enabled: bool,
    pub rpm_limit: u32,
    pub quota_limit_nano_usd: Option<i64>,
    pub quota_used_nano_usd: i64,
    pub allowed_models: Vec<String>,
    pub expires_at_ms: Option<i64>,
    pub version: i64,
    pub last_used_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone)]
pub(super) struct CreateVirtualKeySpec {
    pub user_id: String,
    pub name: String,
    pub rpm_limit: u32,
    pub quota_limit_nano_usd: Option<i64>,
    pub allowed_models: Vec<String>,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone)]
pub(super) struct CreatedVirtualKey {
    pub key: VirtualKeyDto,
    pub plaintext_key: String,
}

#[derive(Debug, Clone)]
pub(super) struct UpdateVirtualKeySpec {
    pub expected_version: i64,
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub rpm_limit: Option<u32>,
    pub quota_limit_nano_usd: Option<Option<i64>>,
    pub allowed_models: Option<Vec<String>>,
    pub expires_at_ms: Option<Option<i64>>,
}

#[derive(Debug, Clone)]
pub(super) struct UpdatedVirtualKey {
    pub key: VirtualKeyDto,
    pub invalidate_limiter: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuthenticatedVirtualKey {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub key_mask: String,
    pub rpm_limit: u32,
    pub quota_limit_nano_usd: Option<i64>,
    pub quota_used_nano_usd: i64,
    pub allowed_models: Vec<String>,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug)]
pub(crate) enum KeyAuthError {
    NotFound,
    ForeignOwner,
    Disabled,
    Expired,
    QuotaExceeded {
        limit_nano_usd: i64,
        used_nano_usd: i64,
    },
    Database(sqlx::Error),
}

impl KeyAuthError {
    pub(crate) fn into_openai_error(self) -> OpenAiError {
        match self {
            Self::NotFound | Self::ForeignOwner | Self::Disabled | Self::Expired => {
                OpenAiError::invalid_api_key("Invalid, disabled, or expired API key")
            }
            Self::QuotaExceeded {
                limit_nano_usd,
                used_nano_usd,
            } => {
                tracing::debug!(
                    limit_nano_usd,
                    used_nano_usd,
                    "virtual key quota limit exceeded"
                );
                OpenAiError::insufficient_quota("Virtual key quota limit exceeded")
            }
            Self::Database(err) => {
                tracing::error!(error = %err, "virtual key authentication query failed");
                OpenAiError::internal("Internal authentication error")
            }
        }
    }

    pub(crate) fn into_api_error(self) -> ApiError {
        match self {
            Self::NotFound => ApiError::not_found("virtual key not found"),
            Self::ForeignOwner => {
                ApiError::forbidden("virtual key does not belong to current user")
            }
            Self::Disabled => ApiError::forbidden("virtual key is disabled"),
            Self::Expired => ApiError::forbidden("virtual key has expired"),
            Self::QuotaExceeded { .. } => ApiError::new(
                axum::http::StatusCode::TOO_MANY_REQUESTS,
                "INSUFFICIENT_QUOTA",
                "virtual key quota limit exceeded",
            ),
            Self::Database(err) => ApiError::from(err),
        }
    }
}

impl From<sqlx::Error> for KeyAuthError {
    fn from(value: sqlx::Error) -> Self {
        Self::Database(value)
    }
}

fn generate_virtual_key_id() -> String {
    let mut bytes = [0_u8; 8];
    rand::rng().fill(&mut bytes);
    format!("vk_{}", hex::encode(bytes))
}

fn parse_virtual_key_row(row: &SqliteRow) -> Result<VirtualKeyDto, ApiError> {
    let enabled_int: i64 = row.try_get("enabled")?;
    let rpm_raw: i64 = row.try_get("rpm_limit")?;
    let rpm_limit = u32::try_from(rpm_raw)
        .map_err(|_| ApiError::internal("corrupt virtual_keys.rpm_limit value"))?;
    let allowed_models_json: String = row.try_get("allowed_models_json")?;
    let allowed_models: Vec<String> = serde_json::from_str(&allowed_models_json)
        .map_err(|_| ApiError::internal("corrupt virtual_keys.allowed_models_json value"))?;

    Ok(VirtualKeyDto {
        id: row.try_get("id")?,
        name: row.try_get("name")?,
        key_mask: row.try_get("key_mask")?,
        enabled: enabled_int != 0,
        rpm_limit,
        quota_limit_nano_usd: row.try_get("quota_limit_nano_usd")?,
        quota_used_nano_usd: row.try_get("quota_used_nano_usd")?,
        allowed_models,
        expires_at_ms: row.try_get("expires_at_ms")?,
        version: row.try_get("version")?,
        last_used_at_ms: row.try_get("last_used_at_ms")?,
        created_at_ms: row.try_get("created_at_ms")?,
        updated_at_ms: row.try_get("updated_at_ms")?,
    })
}

fn verify_active_auth_row(
    row: &SqliteRow,
    now_ms: i64,
) -> Result<AuthenticatedVirtualKey, KeyAuthError> {
    let enabled_int: i64 = row.try_get("enabled")?;
    if enabled_int == 0 {
        return Err(KeyAuthError::Disabled);
    }

    let expires_at_ms: Option<i64> = row.try_get("expires_at_ms")?;
    if let Some(exp) = expires_at_ms
        && exp <= now_ms
    {
        return Err(KeyAuthError::Expired);
    }

    let quota_limit_nano_usd: Option<i64> = row.try_get("quota_limit_nano_usd")?;
    let quota_used_nano_usd: i64 = row.try_get("quota_used_nano_usd")?;
    if let Some(limit) = quota_limit_nano_usd
        && quota_used_nano_usd >= limit
    {
        return Err(KeyAuthError::QuotaExceeded {
            limit_nano_usd: limit,
            used_nano_usd: quota_used_nano_usd,
        });
    }

    let rpm_raw: i64 = row.try_get("rpm_limit")?;
    let rpm_limit = u32::try_from(rpm_raw).unwrap_or(1).clamp(1, 10_000);
    let allowed_models_json: String = row.try_get("allowed_models_json")?;
    let allowed_models: Vec<String> =
        serde_json::from_str(&allowed_models_json).map_err(|e| sqlx::Error::ColumnDecode {
            index: "allowed_models_json".to_string(),
            source: Box::new(e),
        })?;

    Ok(AuthenticatedVirtualKey {
        id: row.try_get("id")?,
        user_id: row.try_get("user_id")?,
        name: row.try_get("name")?,
        key_mask: row.try_get("key_mask")?,
        rpm_limit,
        quota_limit_nano_usd,
        quota_used_nano_usd,
        allowed_models,
        expires_at_ms,
    })
}

pub(crate) async fn count_active_keys_for_user(
    reader: &SqlitePool,
    user_id: &str,
    now_ms: i64,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM virtual_keys
         WHERE user_id = ?
           AND enabled = 1
           AND (expires_at_ms IS NULL OR expires_at_ms > ?)",
    )
    .bind(user_id)
    .bind(now_ms)
    .fetch_one(reader)
    .await
}

pub(crate) async fn count_active_keys_by_users(
    reader: &SqlitePool,
    now_ms: i64,
) -> Result<HashMap<String, i64>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT user_id, COUNT(*) AS cnt
         FROM virtual_keys
         WHERE enabled = 1
           AND (expires_at_ms IS NULL OR expires_at_ms > ?)
         GROUP BY user_id",
    )
    .bind(now_ms)
    .fetch_all(reader)
    .await?;

    let mut out = HashMap::with_capacity(rows.len());
    for row in rows {
        let uid: String = row.try_get("user_id")?;
        let cnt: i64 = row.try_get("cnt")?;
        out.insert(uid, cnt);
    }
    Ok(out)
}

pub(super) async fn list_keys_for_user(
    reader: &SqlitePool,
    user_id: &str,
) -> Result<Vec<VirtualKeyDto>, ApiError> {
    let rows = sqlx::query(
        "SELECT id, name, key_mask, enabled, rpm_limit, quota_limit_nano_usd, quota_used_nano_usd,
                allowed_models_json, expires_at_ms, version, last_used_at_ms, created_at_ms, updated_at_ms
         FROM virtual_keys
         WHERE user_id = ?
         ORDER BY created_at_ms DESC, id DESC",
    )
    .bind(user_id)
    .fetch_all(reader)
    .await?;

    let mut items = Vec::with_capacity(rows.len());
    for row in &rows {
        items.push(parse_virtual_key_row(row)?);
    }
    Ok(items)
}

pub(super) async fn create_virtual_key(
    db: &DbPools,
    spec: CreateVirtualKeySpec,
    now_ms: i64,
) -> Result<CreatedVirtualKey, ApiError> {
    // Hard Invariant #2 & #4: Prepare CSPRNG token, SHA-256 hash, mask, and JSON outside transaction.
    let key_id = generate_virtual_key_id();
    let plaintext_key = crypto::generate_virtual_key_plaintext();
    let key_hash = crypto::sha256_hex(&plaintext_key);
    let key_mask = crypto::mask_secret(&plaintext_key);
    let allowed_models_json = serde_json::to_string(&spec.allowed_models)
        .map_err(|_| ApiError::internal("failed to encode allowedModels JSON"))?;
    let rpm_limit_i64 = i64::from(spec.rpm_limit);

    let mut tx = db.begin_immediate().await?;
    sqlx::query(
        "INSERT INTO virtual_keys (
            id, user_id, name, key_hash, key_mask, enabled, rpm_limit,
            quota_limit_nano_usd, quota_used_nano_usd, allowed_models_json,
            expires_at_ms, version, last_used_at_ms, created_at_ms, updated_at_ms
         ) VALUES (?, ?, ?, ?, ?, 1, ?, ?, 0, ?, ?, 1, NULL, ?, ?)",
    )
    .bind(&key_id)
    .bind(&spec.user_id)
    .bind(&spec.name)
    .bind(&key_hash)
    .bind(&key_mask)
    .bind(rpm_limit_i64)
    .bind(spec.quota_limit_nano_usd)
    .bind(&allowed_models_json)
    .bind(spec.expires_at_ms)
    .bind(now_ms)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(CreatedVirtualKey {
        key: VirtualKeyDto {
            id: key_id,
            name: spec.name,
            key_mask,
            enabled: true,
            rpm_limit: spec.rpm_limit,
            quota_limit_nano_usd: spec.quota_limit_nano_usd,
            quota_used_nano_usd: 0,
            allowed_models: spec.allowed_models,
            expires_at_ms: spec.expires_at_ms,
            version: 1,
            last_used_at_ms: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        },
        plaintext_key,
    })
}

pub(super) async fn update_virtual_key(
    db: &DbPools,
    user_id: &str,
    key_id: &str,
    spec: UpdateVirtualKeySpec,
    now_ms: i64,
) -> Result<UpdatedVirtualKey, ApiError> {
    let mut tx = db.begin_immediate().await?;

    let maybe_row = sqlx::query(
        "SELECT id, name, key_mask, enabled, rpm_limit, quota_limit_nano_usd, quota_used_nano_usd,
                allowed_models_json, expires_at_ms, version, last_used_at_ms, created_at_ms, updated_at_ms
         FROM virtual_keys
         WHERE id = ? AND user_id = ?",
    )
    .bind(key_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = maybe_row else {
        return Err(ApiError::not_found("virtual key not found"));
    };

    let existing = parse_virtual_key_row(&row)?;
    if existing.version != spec.expected_version {
        return Err(ApiError::conflict_stale_version(
            "virtual key configuration was updated by another session; please refresh and retry",
        ));
    }

    let next_expires_at_ms = match spec.expires_at_ms {
        None => existing.expires_at_ms,
        Some(None) => None,
        Some(Some(candidate_exp)) => {
            if Some(candidate_exp) == existing.expires_at_ms && candidate_exp > 0 {
                Some(candidate_exp)
            } else {
                validate_expires_at_ms(Some(candidate_exp), now_ms)?
            }
        }
    };

    let next_name = spec.name.unwrap_or(existing.name);
    let next_enabled = spec.enabled.unwrap_or(existing.enabled);
    let next_rpm_limit = spec.rpm_limit.unwrap_or(existing.rpm_limit);
    let next_quota_limit = match spec.quota_limit_nano_usd {
        Some(next_opt) => next_opt,
        None => existing.quota_limit_nano_usd,
    };
    let next_allowed_models = spec.allowed_models.unwrap_or(existing.allowed_models);
    let next_allowed_models_json = serde_json::to_string(&next_allowed_models)
        .map_err(|_| ApiError::internal("failed to encode allowedModels JSON"))?;

    let next_version = existing
        .version
        .checked_add(1)
        .ok_or_else(|| ApiError::internal("virtual key version overflow"))?;
    let next_updated_at_ms = now_ms.max(existing.updated_at_ms);

    let res = sqlx::query(
        "UPDATE virtual_keys
         SET name = ?,
             enabled = ?,
             rpm_limit = ?,
             quota_limit_nano_usd = ?,
             allowed_models_json = ?,
             expires_at_ms = ?,
             version = ?,
             updated_at_ms = ?
         WHERE id = ? AND user_id = ? AND version = ?",
    )
    .bind(&next_name)
    .bind(i64::from(next_enabled))
    .bind(i64::from(next_rpm_limit))
    .bind(next_quota_limit)
    .bind(&next_allowed_models_json)
    .bind(next_expires_at_ms)
    .bind(next_version)
    .bind(next_updated_at_ms)
    .bind(key_id)
    .bind(user_id)
    .bind(existing.version)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::conflict_stale_version(
            "virtual key configuration was updated by another session; please refresh and retry",
        ));
    }

    tx.commit().await?;

    let invalidate_limiter = next_rpm_limit != existing.rpm_limit || !next_enabled;

    Ok(UpdatedVirtualKey {
        key: VirtualKeyDto {
            id: existing.id,
            name: next_name,
            key_mask: existing.key_mask,
            enabled: next_enabled,
            rpm_limit: next_rpm_limit,
            quota_limit_nano_usd: next_quota_limit,
            quota_used_nano_usd: existing.quota_used_nano_usd,
            allowed_models: next_allowed_models,
            expires_at_ms: next_expires_at_ms,
            version: next_version,
            last_used_at_ms: existing.last_used_at_ms,
            created_at_ms: existing.created_at_ms,
            updated_at_ms: next_updated_at_ms,
        },
        invalidate_limiter,
    })
}

pub(super) async fn delete_virtual_key(
    db: &DbPools,
    user_id: &str,
    key_id: &str,
) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query("DELETE FROM virtual_keys WHERE id = ? AND user_id = ?")
        .bind(key_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("virtual key not found"));
    }

    tx.commit().await?;
    Ok(())
}

pub(crate) async fn authenticate_bearer_key(
    reader: &SqlitePool,
    raw_key: &str,
    now_ms: i64,
) -> Result<AuthenticatedVirtualKey, KeyAuthError> {
    let trimmed = raw_key.trim();
    if !trimmed.starts_with("sk-pilot-") || trimmed.len() < 16 {
        return Err(KeyAuthError::NotFound);
    }

    let key_hash = crypto::sha256_hex(trimmed);
    let maybe_row = sqlx::query(
        "SELECT id, user_id, name, key_mask, enabled, rpm_limit,
                quota_limit_nano_usd, quota_used_nano_usd, allowed_models_json, expires_at_ms
         FROM virtual_keys
         WHERE key_hash = ?",
    )
    .bind(&key_hash)
    .fetch_optional(reader)
    .await?;

    let Some(row) = maybe_row else {
        return Err(KeyAuthError::NotFound);
    };

    verify_active_auth_row(&row, now_ms)
}

pub(crate) async fn authenticate_owned_bearer_key(
    reader: &SqlitePool,
    user_id: &str,
    raw_key: &str,
    now_ms: i64,
) -> Result<AuthenticatedVirtualKey, KeyAuthError> {
    let trimmed = raw_key.trim();
    let trimmed_user_id = user_id.trim();
    if !trimmed.starts_with("sk-pilot-") || trimmed.len() < 16 || trimmed_user_id.is_empty() {
        return Err(KeyAuthError::NotFound);
    }

    let key_hash = crypto::sha256_hex(trimmed);
    let maybe_row = sqlx::query(
        "SELECT id, user_id, name, key_mask, enabled, rpm_limit,
                quota_limit_nano_usd, quota_used_nano_usd, allowed_models_json, expires_at_ms
         FROM virtual_keys
         WHERE key_hash = ?",
    )
    .bind(&key_hash)
    .fetch_optional(reader)
    .await?;

    let Some(row) = maybe_row else {
        return Err(KeyAuthError::NotFound);
    };

    let owner_id: String = row.try_get("user_id")?;
    if owner_id != trimmed_user_id {
        return Err(KeyAuthError::ForeignOwner);
    }

    verify_active_auth_row(&row, now_ms)
}

pub(crate) async fn authenticate_owned_key_by_id(
    reader: &SqlitePool,
    user_id: &str,
    key_id: &str,
    now_ms: i64,
) -> Result<AuthenticatedVirtualKey, KeyAuthError> {
    let trimmed_key_id = key_id.trim();
    let trimmed_user_id = user_id.trim();
    if trimmed_key_id.is_empty() || trimmed_user_id.is_empty() {
        return Err(KeyAuthError::NotFound);
    }

    let maybe_row = sqlx::query(
        "SELECT id, user_id, name, key_mask, enabled, rpm_limit,
                quota_limit_nano_usd, quota_used_nano_usd, allowed_models_json, expires_at_ms
         FROM virtual_keys
         WHERE id = ? AND user_id = ?",
    )
    .bind(trimmed_key_id)
    .bind(trimmed_user_id)
    .fetch_optional(reader)
    .await?;

    let Some(row) = maybe_row else {
        return Err(KeyAuthError::NotFound);
    };

    verify_active_auth_row(&row, now_ms)
}

pub(crate) async fn record_key_spend_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
    cost_nano_usd: i64,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let clamped_cost = cost_nano_usd.max(0);
    let result = sqlx::query(
        "UPDATE virtual_keys
         SET quota_used_nano_usd = quota_used_nano_usd + ?,
             last_used_at_ms = ?,
             updated_at_ms = ?
         WHERE id = ?",
    )
    .bind(clamped_cost)
    .bind(now_ms)
    .bind(now_ms)
    .bind(key_id)
    .execute(conn)
    .await?;
    Ok(result.rows_affected() > 0)
}

pub(crate) async fn virtual_key_exists_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
) -> Result<bool, sqlx::Error> {
    let found: Option<i64> = sqlx::query_scalar("SELECT 1 FROM virtual_keys WHERE id = ? LIMIT 1")
        .bind(key_id)
        .fetch_optional(conn)
        .await?;
    Ok(found.is_some())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    async fn setup_db() -> DbPools {
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES ('u1', 'u1@pilot.local', 'U1', 'h', 'user', 'active', 1000000000, 100, 100),
                    ('u2', 'u2@pilot.local', 'U2', 'h', 'user', 'active', 1000000000, 100, 100)",
        )
        .execute(&db.writer)
        .await
        .unwrap();
        db
    }

    #[tokio::test]
    async fn counts_only_enabled_and_unexpired_virtual_keys_for_target_user() {
        let db = setup_db().await;

        sqlx::query(
            "INSERT INTO virtual_keys (id, user_id, name, key_hash, key_mask, enabled, expires_at_ms, created_at_ms, updated_at_ms)
             VALUES ('k_active_no_exp', 'u1', 'K1', 'h1', 'sk-pilot-1111...1111', 1, NULL, 100, 100),
                    ('k_active_future', 'u1', 'K2', 'h2', 'sk-pilot-2222...2222', 1, 2000, 100, 100),
                    ('k_disabled', 'u1', 'K3', 'h3', 'sk-pilot-3333...3333', 0, NULL, 100, 100),
                    ('k_expired', 'u1', 'K4', 'h4', 'sk-pilot-4444...4444', 1, 1000, 100, 100),
                    ('k_other_user', 'u2', 'K5', 'h5', 'sk-pilot-5555...5555', 1, NULL, 100, 100)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        assert_eq!(
            count_active_keys_for_user(&db.reader, "u1", 1000)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            count_active_keys_for_user(&db.reader, "u2", 1000)
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            count_active_keys_for_user(&db.reader, "u_none", 1000)
                .await
                .unwrap(),
            0
        );
        let by_users = count_active_keys_by_users(&db.reader, 1000).await.unwrap();
        assert_eq!(by_users.get("u1").copied(), Some(2));
        assert_eq!(by_users.get("u2").copied(), Some(1));
        assert!(!by_users.contains_key("u_none"));

        db.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn authenticates_bearer_and_owned_keys_and_accumulates_spend_in_tx() {
        let db = setup_db().await;
        let now = 1_000_000_i64;

        let created = create_virtual_key(
            &db,
            CreateVirtualKeySpec {
                user_id: "u1".to_string(),
                name: "CLI Key".to_string(),
                rpm_limit: 120,
                quota_limit_nano_usd: Some(500),
                allowed_models: vec!["gpt-4o".to_string()],
                expires_at_ms: Some(now + 10_000),
            },
            now,
        )
        .await
        .unwrap();

        assert!(created.plaintext_key.starts_with("sk-pilot-"));

        // Verify SQLite never stores plaintext key
        let stored_hash: String =
            sqlx::query_scalar("SELECT key_hash FROM virtual_keys WHERE id = ?")
                .bind(&created.key.id)
                .fetch_one(&db.reader)
                .await
                .unwrap();
        assert_eq!(stored_hash, crypto::sha256_hex(&created.plaintext_key));
        assert_ne!(stored_hash, created.plaintext_key);

        // Bearer authentication succeeds before expiration and under quota
        let authed = authenticate_bearer_key(&db.reader, &created.plaintext_key, now + 100)
            .await
            .unwrap();
        assert_eq!(authed.id, created.key.id);
        assert_eq!(authed.user_id, "u1");
        assert_eq!(authed.rpm_limit, 120);
        assert_eq!(authed.allowed_models, vec!["gpt-4o".to_string()]);

        // Malformed or unknown bearer keys return NotFound
        assert!(matches!(
            authenticate_bearer_key(&db.reader, "sk-wrong-prefix", now + 100).await,
            Err(KeyAuthError::NotFound)
        ));
        assert!(matches!(
            authenticate_bearer_key(
                &db.reader,
                "sk-pilot-000000000000000000000000000000000000000000000000",
                now + 100
            )
            .await,
            Err(KeyAuthError::NotFound)
        ));

        // Owned ID authentication enforces tenant isolation
        let owned = authenticate_owned_key_by_id(&db.reader, "u1", &created.key.id, now + 100)
            .await
            .unwrap();
        assert_eq!(owned.id, created.key.id);
        assert!(matches!(
            authenticate_owned_key_by_id(&db.reader, "u2", &created.key.id, now + 100).await,
            Err(KeyAuthError::NotFound)
        ));

        // Expiration check
        assert!(matches!(
            authenticate_bearer_key(&db.reader, &created.plaintext_key, now + 10_000).await,
            Err(KeyAuthError::Expired)
        ));

        // Spend accumulation inside BEGIN IMMEDIATE transaction
        let mut tx = db.begin_immediate().await.unwrap();
        assert!(
            virtual_key_exists_in_tx(&mut tx, &created.key.id)
                .await
                .unwrap()
        );
        assert!(
            !virtual_key_exists_in_tx(&mut tx, "vk_missing")
                .await
                .unwrap()
        );
        assert!(
            record_key_spend_in_tx(&mut tx, &created.key.id, 500, now + 200)
                .await
                .unwrap()
        );
        assert!(
            !record_key_spend_in_tx(&mut tx, "vk_missing", 500, now + 200)
                .await
                .unwrap()
        );
        tx.commit().await.unwrap();

        // Quota now at 500 / 500 -> rejected as QuotaExceeded
        assert!(matches!(
            authenticate_bearer_key(&db.reader, &created.plaintext_key, now + 300).await,
            Err(KeyAuthError::QuotaExceeded {
                limit_nano_usd: 500,
                used_nano_usd: 500
            })
        ));

        // Disabling the key returns Disabled
        let updated = update_virtual_key(
            &db,
            "u1",
            &created.key.id,
            UpdateVirtualKeySpec {
                expected_version: 1,
                name: None,
                enabled: Some(false),
                rpm_limit: None,
                quota_limit_nano_usd: None,
                allowed_models: None,
                expires_at_ms: None,
            },
            now + 400,
        )
        .await
        .unwrap();
        assert!(updated.invalidate_limiter);
        assert!(matches!(
            authenticate_bearer_key(&db.reader, &created.plaintext_key, now + 400).await,
            Err(KeyAuthError::Disabled)
        ));

        let listed = list_keys_for_user(&db.reader, "u1").await.unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].quota_used_nano_usd, 500);
        assert_eq!(listed[0].last_used_at_ms, Some(now + 200));
        assert_eq!(listed[0].version, 2);

        db.shutdown().await.unwrap();
    }
}
