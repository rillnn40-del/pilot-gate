//! Multi-tenant invite registration, session cookies, CSRF guard, and `/api/bootstrap`.
//! Sole owner of `users`, `sessions`, and `invite_codes` SQLite tables.

mod domain;
mod http;
mod limiter;
mod repo;
mod turnstile;

pub use domain::{UserRole, UserStatus};
pub use http::{AdminUser, AuthRejection, AuthUser, router, verify_csrf_headers};
pub use limiter::{AuthRateLimiter, REDEEM_USER_RPM, extract_client_ip_key};
pub use repo::BootstrapError;
pub(crate) use turnstile::DEFAULT_TURNSTILE_VERIFY_URL;

use sqlx::{SqliteConnection, SqlitePool};

use crate::shared::config::AppConfig;
use crate::shared::db::DbPools;
use crate::shared::error::ApiError;

pub async fn prune_expired_sessions_batch(
    db: &DbPools,
    now_ms: i64,
    batch_limit: u32,
) -> Result<u64, ApiError> {
    repo::prune_expired_sessions_batch(db, now_ms, batch_limit).await
}

pub async fn ensure_bootstrap_accounts(
    config: &AppConfig,
    db: &DbPools,
) -> Result<(), BootstrapError> {
    repo::ensure_bootstrap_accounts(config, db).await
}

pub(crate) use repo::{AdminUserDto, InviteCodeDto, TenantsAuthSummary};

pub(crate) async fn apply_balance_delta_in_tx(
    conn: &mut SqliteConnection,
    user_id: &str,
    delta_nano_usd: i64,
    now_ms: i64,
) -> Result<AdminUserDto, ApiError> {
    repo::apply_balance_delta_in_tx(conn, user_id, delta_nano_usd, now_ms).await
}

pub(crate) async fn get_user_balance_and_status(
    reader: &SqlitePool,
    user_id: &str,
) -> Result<Option<(UserStatus, i64)>, sqlx::Error> {
    repo::get_user_balance_and_status(reader, user_id).await
}

pub(crate) async fn list_users_bounded(
    reader: &SqlitePool,
    limit: i64,
) -> Result<Vec<AdminUserDto>, ApiError> {
    repo::list_users_bounded(reader, limit).await
}

pub(crate) async fn summarize_users_and_invites(
    reader: &SqlitePool,
    now_ms: i64,
) -> Result<TenantsAuthSummary, ApiError> {
    repo::summarize_users_and_invites(reader, now_ms).await
}

pub(crate) async fn set_user_status(
    db: &DbPools,
    actor_admin_id: &str,
    target_user_id: &str,
    status: UserStatus,
    now_ms: i64,
) -> Result<AdminUserDto, ApiError> {
    repo::set_user_status(db, actor_admin_id, target_user_id, status, now_ms).await
}

pub(crate) async fn issue_invite_codes(
    db: &DbPools,
    created_by: &str,
    count: usize,
    note: &str,
    expires_at_ms: Option<i64>,
    now_ms: i64,
) -> Result<Vec<InviteCodeDto>, ApiError> {
    repo::issue_invite_codes(db, created_by, count, note, expires_at_ms, now_ms).await
}

pub(crate) async fn list_invite_codes_bounded(
    reader: &SqlitePool,
    limit: i64,
) -> Result<Vec<InviteCodeDto>, ApiError> {
    repo::list_invite_codes_bounded(reader, limit).await
}
