use std::collections::HashSet;
use std::fmt;

use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};

use super::domain::{UserRole, UserStatus, generate_invite_code};
use crate::shared::config::{AppConfig, ConfigError};
use crate::shared::crypto::{self, CryptoError};
use crate::shared::db::DbPools;
use crate::shared::error::{ApiError, now_ms};
use crate::shared::money::NANO_PER_USD;

pub(super) const SESSION_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1_000;
pub(super) const SESSION_COOKIE_NAME: &str = "pilot_session";
pub(super) const SESSION_COOKIE_MAX_AGE_SECS: i64 = 7 * 24 * 60 * 60;

const DEV_DEMO_EMAIL: &str = "demo@pilot.local";
const DEV_DEMO_PASSWORD: &str = "pilot-user-dev";
const DEV_DEMO_INVITE_CODE: &str = "INV-PILOT-2026";
const DEV_ADMIN_INITIAL_BALANCE_NANO_USD: i64 = 100 * NANO_PER_USD;
const DEV_DEMO_INITIAL_BALANCE_NANO_USD: i64 = 25 * NANO_PER_USD;

#[derive(Debug)]
pub enum BootstrapError {
    Config(ConfigError),
    Database(sqlx::Error),
    Crypto(CryptoError),
}

impl fmt::Display for BootstrapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(err) => write!(f, "{err}"),
            Self::Database(err) => write!(f, "bootstrap database error: {err}"),
            Self::Crypto(err) => write!(f, "bootstrap crypto error: {err}"),
        }
    }
}

impl std::error::Error for BootstrapError {}

impl From<ConfigError> for BootstrapError {
    fn from(value: ConfigError) -> Self {
        Self::Config(value)
    }
}

impl From<sqlx::Error> for BootstrapError {
    fn from(value: sqlx::Error) -> Self {
        Self::Database(value)
    }
}

impl From<CryptoError> for BootstrapError {
    fn from(value: CryptoError) -> Self {
        Self::Crypto(value)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AdminUserDto {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub role: UserRole,
    pub status: UserStatus,
    pub balance_nano_usd: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InviteCodeDto {
    pub code: String,
    pub note: String,
    pub created_by: String,
    pub used_by: Option<String>,
    pub used_at_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TenantsAuthSummary {
    pub total_users: i64,
    pub active_users: i64,
    pub total_invites: i64,
    pub unused_invites: i64,
}

#[derive(Debug, Clone)]
pub(super) struct UserAuthRecord {
    pub id: String,
    pub email: String,
    pub display_name: String,
    pub password_hash: String,
    pub role: UserRole,
    pub status: UserStatus,
    pub balance_nano_usd: i64,
}

#[derive(Debug, Clone)]
pub(super) struct SessionPrincipalRecord {
    pub session_id: String,
    pub csrf_token: String,
    pub expires_at_ms: i64,
    pub user_id: String,
    pub email: String,
    pub display_name: String,
    pub role: UserRole,
    pub status: UserStatus,
    pub balance_nano_usd: i64,
}

#[derive(Debug, Clone)]
pub(super) struct CreatedSession {
    pub raw_cookie_token: String,
    pub csrf_token: String,
    pub user_id: String,
    pub email: String,
    pub display_name: String,
    pub role: UserRole,
    pub balance_nano_usd: i64,
}

fn generate_user_id() -> String {
    let mut bytes = [0_u8; 8];
    rand::rng().fill(&mut bytes);
    format!("usr_{}", hex::encode(bytes))
}

async fn hash_password_off_tx(password: String) -> Result<String, CryptoError> {
    tokio::task::spawn_blocking(move || crypto::hash_password(&password))
        .await
        .map_err(|_| CryptoError::PasswordHashFailed)?
}

pub(super) async fn has_admin_user(reader: &SqlitePool) -> Result<bool, sqlx::Error> {
    let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE role = 'admin')")
        .fetch_one(reader)
        .await?;
    Ok(exists != 0)
}

pub(super) async fn preflight_invite_code_valid(
    reader: &SqlitePool,
    normalized_invite_code: &str,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    let row = sqlx::query(
        "SELECT used_by, expires_at_ms, revoked_at_ms
         FROM invite_codes
         WHERE code = ?",
    )
    .bind(normalized_invite_code)
    .fetch_optional(reader)
    .await?;

    let Some(row) = row else {
        return Ok(false);
    };
    let used_by: Option<String> = row.try_get("used_by")?;
    let expires_at_ms: Option<i64> = row.try_get("expires_at_ms")?;
    let revoked_at_ms: Option<i64> = row.try_get("revoked_at_ms")?;
    Ok(
        used_by.is_none()
            && revoked_at_ms.is_none()
            && expires_at_ms.is_none_or(|exp| exp > now_ms),
    )
}

pub(super) async fn ensure_bootstrap_accounts(
    config: &AppConfig,
    db: &DbPools,
) -> Result<(), BootstrapError> {
    let has_admin = has_admin_user(&db.reader).await?;
    let maybe_admin = config.validate_bootstrap_admin(has_admin)?;

    if !config.dev {
        if has_admin {
            return Ok(());
        }
        let Some(admin_spec) = maybe_admin else {
            return Err(ConfigError::MissingBootstrapAdmin("PILOT_ADMIN_EMAIL").into());
        };
        let normalized_email = admin_spec.email.trim().to_ascii_lowercase();
        // Hard Invariant #2: Argon2id MUST run outside BEGIN IMMEDIATE transaction!
        let admin_hash = hash_password_off_tx(admin_spec.password).await?;
        let now = now_ms();
        let new_admin_id = generate_user_id();

        let mut tx = db.begin_immediate().await?;
        let exists_now: i64 =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE role = 'admin')")
                .fetch_one(&mut *tx)
                .await?;
        if exists_now == 0 {
            sqlx::query(
                "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
                 VALUES (?, ?, 'Administrator', ?, 'admin', 'active', 0, ?, ?)",
            )
            .bind(&new_admin_id)
            .bind(&normalized_email)
            .bind(&admin_hash)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
        }
        tx.commit().await?;
        return Ok(());
    }

    // `--dev` mode: idempotently seed demo admin, demo tenant, and demo invite code.
    let Some(admin_spec) = maybe_admin else {
        return Err(ConfigError::MissingBootstrapAdmin("PILOT_ADMIN_EMAIL").into());
    };
    let admin_email = admin_spec.email.trim().to_ascii_lowercase();

    let admin_exists: i64 =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE email = ?)")
            .bind(&admin_email)
            .fetch_one(&db.reader)
            .await?;
    let demo_exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE email = ?)")
        .bind(DEV_DEMO_EMAIL)
        .fetch_one(&db.reader)
        .await?;

    // Compute Argon2id hashes BEFORE acquiring writer transaction lock.
    let prehashed_admin = if admin_exists == 0 {
        Some(hash_password_off_tx(admin_spec.password).await?)
    } else {
        None
    };
    let prehashed_demo = if demo_exists == 0 {
        Some(hash_password_off_tx(DEV_DEMO_PASSWORD.to_string()).await?)
    } else {
        None
    };

    let now = now_ms();
    let candidate_admin_id = generate_user_id();
    let candidate_demo_id = generate_user_id();

    let mut tx = db.begin_immediate().await?;

    let existing_admin_id: Option<String> =
        sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
            .bind(&admin_email)
            .fetch_optional(&mut *tx)
            .await?;

    let admin_id = match existing_admin_id {
        Some(id) => id,
        None => {
            let Some(ref hash) = prehashed_admin else {
                return Err(CryptoError::PasswordHashFailed.into());
            };
            sqlx::query(
                "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
                 VALUES (?, ?, 'Pilot Admin', ?, 'admin', 'active', ?, ?, ?)",
            )
            .bind(&candidate_admin_id)
            .bind(&admin_email)
            .bind(hash)
            .bind(DEV_ADMIN_INITIAL_BALANCE_NANO_USD)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            candidate_admin_id
        }
    };

    let existing_demo_id: Option<String> =
        sqlx::query_scalar("SELECT id FROM users WHERE email = ?")
            .bind(DEV_DEMO_EMAIL)
            .fetch_optional(&mut *tx)
            .await?;

    if existing_demo_id.is_none()
        && let Some(ref demo_hash) = prehashed_demo
    {
        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES (?, ?, 'Demo Tenant', ?, 'user', 'active', ?, ?, ?)",
        )
        .bind(&candidate_demo_id)
        .bind(DEV_DEMO_EMAIL)
        .bind(demo_hash)
        .bind(DEV_DEMO_INITIAL_BALANCE_NANO_USD)
        .bind(now)
        .bind(now)
        .execute(&mut *tx)
        .await?;
    }

    sqlx::query(
        "INSERT OR IGNORE INTO invite_codes (code, note, created_by, used_by, used_at_ms, expires_at_ms, created_at_ms)
         VALUES (?, 'Dev bootstrap invite code', ?, NULL, NULL, NULL, ?)",
    )
    .bind(DEV_DEMO_INVITE_CODE)
    .bind(&admin_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(())
}

pub(super) async fn find_user_by_email(
    reader: &SqlitePool,
    normalized_email: &str,
) -> Result<Option<UserAuthRecord>, ApiError> {
    let maybe_row = sqlx::query(
        "SELECT id, email, display_name, password_hash, role, status, balance_nano_usd
         FROM users
         WHERE email = ?",
    )
    .bind(normalized_email)
    .fetch_optional(reader)
    .await?;

    let Some(row) = maybe_row else {
        return Ok(None);
    };

    let role_str: String = row.try_get("role")?;
    let status_str: String = row.try_get("status")?;
    let role = UserRole::parse(&role_str).ok_or_else(|| ApiError::internal("corrupt user role"))?;
    let status =
        UserStatus::parse(&status_str).ok_or_else(|| ApiError::internal("corrupt user status"))?;

    Ok(Some(UserAuthRecord {
        id: row.try_get("id")?,
        email: row.try_get("email")?,
        display_name: row.try_get("display_name")?,
        password_hash: row.try_get("password_hash")?,
        role,
        status,
        balance_nano_usd: row.try_get("balance_nano_usd")?,
    }))
}

pub(super) async fn create_session_for_user(
    db: &DbPools,
    user: &UserAuthRecord,
    now_ms: i64,
) -> Result<CreatedSession, ApiError> {
    let raw_cookie_token = crypto::generate_session_token();
    let session_id = crypto::sha256_hex(&raw_cookie_token);
    let csrf_token = crypto::generate_csrf_token();
    let expires_at_ms = now_ms
        .checked_add(SESSION_TTL_MS)
        .ok_or_else(|| ApiError::internal("session expiration timestamp overflow"))?;

    let mut tx = db.begin_immediate().await?;
    // Opportunistically purge expired sessions for this user while writing the new session.
    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND expires_at_ms <= ?")
        .bind(&user.id)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;

    sqlx::query(
        "INSERT INTO sessions (id, user_id, csrf_token, expires_at_ms, created_at_ms)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&session_id)
    .bind(&user.id)
    .bind(&csrf_token)
    .bind(expires_at_ms)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(CreatedSession {
        raw_cookie_token,
        csrf_token,
        user_id: user.id.clone(),
        email: user.email.clone(),
        display_name: user.display_name.clone(),
        role: user.role,
        balance_nano_usd: user.balance_nano_usd,
    })
}

pub(super) async fn register_user_with_invite(
    db: &DbPools,
    normalized_email: &str,
    display_name: &str,
    prehashed_password: &str,
    normalized_invite_code: &str,
    now_ms: i64,
) -> Result<CreatedSession, ApiError> {
    let new_user_id = generate_user_id();
    let raw_cookie_token = crypto::generate_session_token();
    let session_id = crypto::sha256_hex(&raw_cookie_token);
    let csrf_token = crypto::generate_csrf_token();
    let expires_at_ms = now_ms
        .checked_add(SESSION_TTL_MS)
        .ok_or_else(|| ApiError::internal("session expiration timestamp overflow"))?;

    let mut tx = db.begin_immediate().await?;

    // 1. Validate invite code state inside BEGIN IMMEDIATE writer lock
    let invite_row = sqlx::query(
        "SELECT used_by, expires_at_ms, revoked_at_ms
         FROM invite_codes
         WHERE code = ?",
    )
    .bind(normalized_invite_code)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(invite_row) = invite_row else {
        return Err(ApiError::code_invalid("invite code is invalid"));
    };

    let used_by: Option<String> = invite_row.try_get("used_by")?;
    let invite_expires_at_ms: Option<i64> = invite_row.try_get("expires_at_ms")?;
    let revoked_at_ms: Option<i64> = invite_row.try_get("revoked_at_ms")?;
    if used_by.is_some()
        || revoked_at_ms.is_some()
        || invite_expires_at_ms.is_some_and(|exp| exp <= now_ms)
    {
        return Err(ApiError::code_invalid("invite code is invalid or expired"));
    }

    // 2. Check email uniqueness before consuming invite code
    let email_exists: i64 =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE email = ?)")
            .bind(normalized_email)
            .fetch_one(&mut *tx)
            .await?;
    if email_exists != 0 {
        return Err(
            ApiError::conflict_already_used("email is already registered")
                .with_field("email", "email is already registered"),
        );
    }

    // 3. Insert user first so invite_codes.used_by FK -> users(id) is satisfied
    sqlx::query(
        "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
         VALUES (?, ?, ?, ?, 'user', 'active', 0, ?, ?)",
    )
    .bind(&new_user_id)
    .bind(normalized_email)
    .bind(display_name)
    .bind(prehashed_password)
    .bind(now_ms)
    .bind(now_ms)
    .execute(&mut *tx)
    .await
    .map_err(|err| {
        if is_unique_violation(&err) {
            ApiError::conflict_already_used("email is already registered")
                .with_field("email", "email is already registered")
        } else {
            ApiError::from(err)
        }
    })?;

    // 4. Atomically claim one-time invite code with conditional WHERE guard
    let claim_res = sqlx::query(
        "UPDATE invite_codes
         SET used_by = ?, used_at_ms = ?
         WHERE code = ?
           AND used_by IS NULL
           AND revoked_at_ms IS NULL
           AND (expires_at_ms IS NULL OR expires_at_ms > ?)",
    )
    .bind(&new_user_id)
    .bind(now_ms)
    .bind(normalized_invite_code)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    if claim_res.rows_affected() != 1 {
        return Err(ApiError::code_invalid(
            "invite code is invalid or already used",
        ));
    }

    // 5. Create initial authenticated session in the same atomic transaction
    sqlx::query(
        "INSERT INTO sessions (id, user_id, csrf_token, expires_at_ms, created_at_ms)
         VALUES (?, ?, ?, ?, ?)",
    )
    .bind(&session_id)
    .bind(&new_user_id)
    .bind(&csrf_token)
    .bind(expires_at_ms)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    Ok(CreatedSession {
        raw_cookie_token,
        csrf_token,
        user_id: new_user_id,
        email: normalized_email.to_string(),
        display_name: display_name.to_string(),
        role: UserRole::User,
        balance_nano_usd: 0,
    })
}

pub(super) async fn find_session_principal(
    reader: &SqlitePool,
    raw_cookie_token: &str,
) -> Result<Option<SessionPrincipalRecord>, ApiError> {
    let session_id = crypto::sha256_hex(raw_cookie_token);
    let maybe_row = sqlx::query(
        "SELECT s.id AS session_id,
                s.csrf_token,
                s.expires_at_ms,
                u.id AS user_id,
                u.email,
                u.display_name,
                u.role,
                u.status,
                u.balance_nano_usd
         FROM sessions s
         INNER JOIN users u ON u.id = s.user_id
         WHERE s.id = ?",
    )
    .bind(&session_id)
    .fetch_optional(reader)
    .await?;

    let Some(row) = maybe_row else {
        return Ok(None);
    };

    let role_str: String = row.try_get("role")?;
    let status_str: String = row.try_get("status")?;
    let role = UserRole::parse(&role_str).ok_or_else(|| ApiError::internal("corrupt user role"))?;
    let status =
        UserStatus::parse(&status_str).ok_or_else(|| ApiError::internal("corrupt user status"))?;

    Ok(Some(SessionPrincipalRecord {
        session_id: row.try_get("session_id")?,
        csrf_token: row.try_get("csrf_token")?,
        expires_at_ms: row.try_get("expires_at_ms")?,
        user_id: row.try_get("user_id")?,
        email: row.try_get("email")?,
        display_name: row.try_get("display_name")?,
        role,
        status,
        balance_nano_usd: row.try_get("balance_nano_usd")?,
    }))
}

pub(super) async fn delete_session_by_id(db: &DbPools, session_id: &str) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;
    sqlx::query("DELETE FROM sessions WHERE id = ?")
        .bind(session_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

pub(super) async fn prune_expired_sessions_batch(
    db: &DbPools,
    now_ms: i64,
    batch_limit: u32,
) -> Result<u64, ApiError> {
    if batch_limit == 0 {
        return Ok(0);
    }
    let limit = i64::from(batch_limit);
    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query(
        "DELETE FROM sessions
         WHERE id IN (
             SELECT id FROM sessions WHERE expires_at_ms <= ? ORDER BY expires_at_ms ASC LIMIT ?
         )",
    )
    .bind(now_ms)
    .bind(limit)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected())
}

pub(super) async fn apply_balance_delta_in_tx(
    conn: &mut SqliteConnection,
    user_id: &str,
    delta_nano_usd: i64,
    now_ms: i64,
) -> Result<AdminUserDto, ApiError> {
    let maybe_row = sqlx::query(
        "SELECT id, email, display_name, role, status, balance_nano_usd, created_at_ms
         FROM users
         WHERE id = ?",
    )
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;

    let Some(row) = maybe_row else {
        return Err(ApiError::not_found("user not found"));
    };

    let current_balance: i64 = row.try_get("balance_nano_usd")?;
    // Checked i64 addition prevents SQLite silent promotion to REAL (f64) on overflow!
    let new_balance = current_balance
        .checked_add(delta_nano_usd)
        .ok_or_else(|| ApiError::validation_failed("wallet balance overflow"))?;

    sqlx::query(
        "UPDATE users
         SET balance_nano_usd = ?, updated_at_ms = ?
         WHERE id = ?",
    )
    .bind(new_balance)
    .bind(now_ms)
    .bind(user_id)
    .execute(&mut *conn)
    .await?;

    let role_str: String = row.try_get("role")?;
    let status_str: String = row.try_get("status")?;
    let role = UserRole::parse(&role_str).ok_or_else(|| ApiError::internal("corrupt user role"))?;
    let status =
        UserStatus::parse(&status_str).ok_or_else(|| ApiError::internal("corrupt user status"))?;

    Ok(AdminUserDto {
        id: row.try_get("id")?,
        email: row.try_get("email")?,
        display_name: row.try_get("display_name")?,
        role,
        status,
        balance_nano_usd: new_balance,
        created_at_ms: row.try_get("created_at_ms")?,
        updated_at_ms: now_ms,
    })
}

pub(super) async fn get_user_balance_and_status(
    reader: &SqlitePool,
    user_id: &str,
) -> Result<Option<(UserStatus, i64)>, sqlx::Error> {
    let maybe_row = sqlx::query("SELECT status, balance_nano_usd FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(reader)
        .await?;

    let Some(row) = maybe_row else {
        return Ok(None);
    };

    let status_str: String = row.try_get("status")?;
    let status = UserStatus::parse(&status_str).unwrap_or(UserStatus::Disabled);
    let balance: i64 = row.try_get("balance_nano_usd")?;
    Ok(Some((status, balance)))
}

pub(super) async fn list_users_bounded(
    reader: &SqlitePool,
    limit: i64,
) -> Result<Vec<AdminUserDto>, ApiError> {
    let rows = sqlx::query(
        "SELECT id, email, display_name, role, status, balance_nano_usd, created_at_ms, updated_at_ms
         FROM users
         ORDER BY created_at_ms DESC, id DESC
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(reader)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let role_str: String = row.try_get("role")?;
        let status_str: String = row.try_get("status")?;
        let role =
            UserRole::parse(&role_str).ok_or_else(|| ApiError::internal("corrupt user role"))?;
        let status = UserStatus::parse(&status_str)
            .ok_or_else(|| ApiError::internal("corrupt user status"))?;
        out.push(AdminUserDto {
            id: row.try_get("id")?,
            email: row.try_get("email")?,
            display_name: row.try_get("display_name")?,
            role,
            status,
            balance_nano_usd: row.try_get("balance_nano_usd")?,
            created_at_ms: row.try_get("created_at_ms")?,
            updated_at_ms: row.try_get("updated_at_ms")?,
        });
    }
    Ok(out)
}

#[cfg(test)]
pub(super) async fn list_users(reader: &SqlitePool) -> Result<Vec<AdminUserDto>, ApiError> {
    list_users_bounded(reader, 500).await
}

pub(super) async fn get_user_password_hash(
    reader: &SqlitePool,
    user_id: &str,
) -> Result<Option<String>, ApiError> {
    let hash = sqlx::query_scalar("SELECT password_hash FROM users WHERE id = ?")
        .bind(user_id)
        .fetch_optional(reader)
        .await?;
    Ok(hash)
}

pub(super) async fn user_exists(reader: &SqlitePool, user_id: &str) -> Result<bool, ApiError> {
    let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id = ?)")
        .bind(user_id)
        .fetch_one(reader)
        .await?;
    Ok(exists != 0)
}

pub(super) async fn update_own_password_and_revoke_other_sessions(
    db: &DbPools,
    user_id: &str,
    keep_session_id: &str,
    new_password_hash: &str,
    now_ms: i64,
) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query(
        "UPDATE users
         SET password_hash = ?, updated_at_ms = ?
         WHERE id = ?",
    )
    .bind(new_password_hash)
    .bind(now_ms)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("user not found"));
    }

    sqlx::query("DELETE FROM sessions WHERE user_id = ? AND id != ?")
        .bind(user_id)
        .bind(keep_session_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

pub(super) async fn admin_reset_user_password(
    db: &DbPools,
    target_user_id: &str,
    new_password_hash: &str,
    now_ms: i64,
) -> Result<(), ApiError> {
    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query(
        "UPDATE users
         SET password_hash = ?, updated_at_ms = ?
         WHERE id = ?",
    )
    .bind(new_password_hash)
    .bind(now_ms)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("user not found"));
    }

    sqlx::query("DELETE FROM sessions WHERE user_id = ?")
        .bind(target_user_id)
        .execute(&mut *tx)
        .await?;

    tx.commit().await?;
    Ok(())
}

pub(super) async fn set_user_status(
    db: &DbPools,
    actor_admin_id: &str,
    target_user_id: &str,
    status: UserStatus,
    now_ms: i64,
) -> Result<AdminUserDto, ApiError> {
    if actor_admin_id == target_user_id && status == UserStatus::Disabled {
        return Err(ApiError::validation_failed(
            "administrators cannot disable their own account",
        ));
    }

    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query(
        "UPDATE users
         SET status = ?, updated_at_ms = ?
         WHERE id = ?",
    )
    .bind(status.as_str())
    .bind(now_ms)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await?;

    if res.rows_affected() == 0 {
        return Err(ApiError::not_found("user not found"));
    }

    if status == UserStatus::Disabled {
        sqlx::query("DELETE FROM sessions WHERE user_id = ?")
            .bind(target_user_id)
            .execute(&mut *tx)
            .await?;
    }

    let row = sqlx::query(
        "SELECT id, email, display_name, role, status, balance_nano_usd, created_at_ms, updated_at_ms
         FROM users
         WHERE id = ?",
    )
    .bind(target_user_id)
    .fetch_one(&mut *tx)
    .await?;

    tx.commit().await?;

    let role_str: String = row.try_get("role")?;
    let status_str: String = row.try_get("status")?;
    let role = UserRole::parse(&role_str).ok_or_else(|| ApiError::internal("corrupt user role"))?;
    let parsed_status =
        UserStatus::parse(&status_str).ok_or_else(|| ApiError::internal("corrupt user status"))?;

    Ok(AdminUserDto {
        id: row.try_get("id")?,
        email: row.try_get("email")?,
        display_name: row.try_get("display_name")?,
        role,
        status: parsed_status,
        balance_nano_usd: row.try_get("balance_nano_usd")?,
        created_at_ms: row.try_get("created_at_ms")?,
        updated_at_ms: row.try_get("updated_at_ms")?,
    })
}

pub(super) async fn issue_invite_codes(
    db: &DbPools,
    created_by: &str,
    count: usize,
    note: &str,
    expires_at_ms: Option<i64>,
    now_ms: i64,
) -> Result<Vec<InviteCodeDto>, ApiError> {
    if !(1..=50).contains(&count) {
        return Err(
            ApiError::validation_failed("count must be between 1 and 50")
                .with_field("count", "must be between 1 and 50"),
        );
    }
    let trimmed_note = note.trim();
    if trimmed_note.chars().count() > 120 {
        return Err(
            ApiError::validation_failed("note must be at most 120 characters")
                .with_field("note", "must be at most 120 characters"),
        );
    }

    let mut codes = Vec::with_capacity(count);
    let mut seen = HashSet::with_capacity(count);
    while codes.len() < count {
        let candidate = generate_invite_code();
        if seen.insert(candidate.clone()) {
            codes.push(candidate);
        }
    }

    let mut tx = db.begin_immediate().await?;
    let mut created = Vec::with_capacity(count);
    for code in codes {
        sqlx::query(
            "INSERT INTO invite_codes (code, note, created_by, used_by, used_at_ms, expires_at_ms, created_at_ms)
             VALUES (?, ?, ?, NULL, NULL, ?, ?)",
        )
        .bind(&code)
        .bind(trimmed_note)
        .bind(created_by)
        .bind(expires_at_ms)
        .bind(now_ms)
        .execute(&mut *tx)
        .await?;

        created.push(InviteCodeDto {
            code,
            note: trimmed_note.to_string(),
            created_by: created_by.to_string(),
            used_by: None,
            used_at_ms: None,
            expires_at_ms,
            revoked_at_ms: None,
            created_at_ms: now_ms,
        });
    }
    tx.commit().await?;
    Ok(created)
}

pub(super) async fn list_invite_codes_bounded(
    reader: &SqlitePool,
    limit: i64,
) -> Result<Vec<InviteCodeDto>, ApiError> {
    let rows = sqlx::query(
        "SELECT code, note, created_by, used_by, used_at_ms, expires_at_ms, revoked_at_ms, created_at_ms
         FROM invite_codes
         ORDER BY created_at_ms DESC, code ASC
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(reader)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(InviteCodeDto {
            code: row.try_get("code")?,
            note: row.try_get("note")?,
            created_by: row.try_get("created_by")?,
            used_by: row.try_get("used_by")?,
            used_at_ms: row.try_get("used_at_ms")?,
            expires_at_ms: row.try_get("expires_at_ms")?,
            revoked_at_ms: row.try_get("revoked_at_ms")?,
            created_at_ms: row.try_get("created_at_ms")?,
        });
    }
    Ok(out)
}

#[cfg(test)]
pub(super) async fn list_invite_codes(reader: &SqlitePool) -> Result<Vec<InviteCodeDto>, ApiError> {
    list_invite_codes_bounded(reader, 500).await
}

pub(super) async fn revoke_invite_code(
    db: &DbPools,
    normalized_code: &str,
    now_ms: i64,
) -> Result<InviteCodeDto, ApiError> {
    let mut tx = db.begin_immediate().await?;

    let maybe_row = sqlx::query(
        "SELECT code, note, created_by, used_by, used_at_ms, expires_at_ms, revoked_at_ms, created_at_ms
         FROM invite_codes
         WHERE code = ?",
    )
    .bind(normalized_code)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = maybe_row else {
        return Err(ApiError::not_found("invite code not found"));
    };

    let used_by: Option<String> = row.try_get("used_by")?;
    if used_by.is_some() {
        return Err(ApiError::conflict_already_used(
            "invite code has already been used",
        ));
    }

    let existing_revoked: Option<i64> = row.try_get("revoked_at_ms")?;
    let effective_revoked = match existing_revoked {
        Some(ts) => ts,
        None => {
            sqlx::query(
                "UPDATE invite_codes
                 SET revoked_at_ms = ?
                 WHERE code = ? AND used_by IS NULL",
            )
            .bind(now_ms)
            .bind(normalized_code)
            .execute(&mut *tx)
            .await?;
            now_ms
        }
    };

    let dto = InviteCodeDto {
        code: row.try_get("code")?,
        note: row.try_get("note")?,
        created_by: row.try_get("created_by")?,
        used_by: None,
        used_at_ms: row.try_get("used_at_ms")?,
        expires_at_ms: row.try_get("expires_at_ms")?,
        revoked_at_ms: Some(effective_revoked),
        created_at_ms: row.try_get("created_at_ms")?,
    };
    tx.commit().await?;
    Ok(dto)
}

pub(super) async fn summarize_users_and_invites(
    reader: &SqlitePool,
    now_ms: i64,
) -> Result<TenantsAuthSummary, ApiError> {
    let user_row = sqlx::query(
        "SELECT COUNT(*) AS total_users,
                COALESCE(SUM(CASE WHEN status = 'active' THEN 1 ELSE 0 END), 0) AS active_users
         FROM users",
    )
    .fetch_one(reader)
    .await?;

    let inv_row = sqlx::query(
        "SELECT COUNT(*) AS total_invites,
                COALESCE(SUM(CASE
                    WHEN used_by IS NULL
                     AND revoked_at_ms IS NULL
                     AND (expires_at_ms IS NULL OR expires_at_ms > ?)
                    THEN 1 ELSE 0 END), 0) AS unused_invites
         FROM invite_codes",
    )
    .bind(now_ms)
    .fetch_one(reader)
    .await?;

    Ok(TenantsAuthSummary {
        total_users: user_row.try_get("total_users")?,
        active_users: user_row.try_get("active_users")?,
        total_invites: inv_row.try_get("total_invites")?,
        unused_invites: inv_row.try_get("unused_invites")?,
    })
}

fn is_unique_violation(err: &sqlx::Error) -> bool {
    match err {
        sqlx::Error::Database(db_err) => db_err.is_unique_violation(),
        _ => false,
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dev_bootstrap_is_idempotent_and_seeds_admin_demo_and_invite() {
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();

        let cfg = AppConfig::parse_from(["pilot-gate", "--dev"]).unwrap();
        ensure_bootstrap_accounts(&cfg, &db).await.unwrap();
        // Second call must be 100% idempotent
        ensure_bootstrap_accounts(&cfg, &db).await.unwrap();

        let admin = find_user_by_email(&db.reader, "admin@pilot.local")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(admin.role, UserRole::Admin);
        assert_eq!(admin.status, UserStatus::Active);
        assert!(crypto::verify_password("pilot-admin-dev", &admin.password_hash).unwrap());
        assert!(admin.balance_nano_usd >= 100 * NANO_PER_USD);

        let demo = find_user_by_email(&db.reader, "demo@pilot.local")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(demo.role, UserRole::User);
        assert_eq!(demo.status, UserStatus::Active);
        assert!(crypto::verify_password("pilot-user-dev", &demo.password_hash).unwrap());
        assert!(demo.balance_nano_usd > 0);

        let invites = list_invite_codes(&db.reader).await.unwrap();
        assert!(
            invites
                .iter()
                .any(|c| c.code == "INV-PILOT-2026" && c.used_by.is_none())
        );

        db.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cross_slice_narrow_repo_functions_enforce_invariants() {
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();
        let cfg = AppConfig::parse_from(["pilot-gate", "--dev"]).unwrap();
        ensure_bootstrap_accounts(&cfg, &db).await.unwrap();

        let users = list_users(&db.reader).await.unwrap();
        assert_eq!(users.len(), 2);
        let admin = users.iter().find(|u| u.role == UserRole::Admin).unwrap();
        let demo = users.iter().find(|u| u.role == UserRole::User).unwrap();

        // Admin cannot disable self
        let self_disable = set_user_status(&db, &admin.id, &admin.id, UserStatus::Disabled, 2000)
            .await
            .unwrap_err();
        assert_eq!(self_disable.code, "VALIDATION_FAILED");

        // Balance delta inside BEGIN IMMEDIATE updates deterministically and blocks i64 overflow
        let mut tx = db.begin_immediate().await.unwrap();
        let updated = apply_balance_delta_in_tx(&mut tx, &demo.id, 5 * NANO_PER_USD, 2100)
            .await
            .unwrap();
        assert_eq!(
            updated.balance_nano_usd,
            demo.balance_nano_usd + 5 * NANO_PER_USD
        );
        let overflow_err = apply_balance_delta_in_tx(&mut tx, &demo.id, i64::MAX, 2100)
            .await
            .unwrap_err();
        assert_eq!(overflow_err.code, "VALIDATION_FAILED");
        tx.commit().await.unwrap();

        // Batch invite issuance, atomic invite registration, and session lifecycle
        let issued = issue_invite_codes(&db, &admin.id, 3, "team batch", Some(999_999), 2200)
            .await
            .unwrap();
        assert_eq!(issued.len(), 3);
        assert!(has_admin_user(&db.reader).await.unwrap());
        assert!(
            preflight_invite_code_valid(&db.reader, &issued[0].code, 2300)
                .await
                .unwrap()
        );
        assert!(
            !preflight_invite_code_valid(&db.reader, "INV-MISSING", 2300)
                .await
                .unwrap()
        );
        let status_bal = get_user_balance_and_status(&db.reader, &demo.id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(status_bal.0, UserStatus::Active);

        let prehash = crypto::hash_password("new-tenant-pass").unwrap();
        let created_sess = register_user_with_invite(
            &db,
            "new@pilot.local",
            "New Tenant",
            &prehash,
            &issued[0].code,
            2500,
        )
        .await
        .unwrap();

        let principal = find_session_principal(&db.reader, &created_sess.raw_cookie_token)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(principal.user_id, created_sess.user_id);

        delete_session_by_id(&db, &principal.session_id)
            .await
            .unwrap();
        assert!(
            find_session_principal(&db.reader, &created_sess.raw_cookie_token)
                .await
                .unwrap()
                .is_none()
        );

        db.shutdown().await.unwrap();
    }
}
