//! Virtual sub-key lifecycle, optimistic concurrency (`expectedVersion`), and GCRA RPM limiter.
//! Owns the `virtual_keys` SQLite table.

mod domain;
mod http;
mod limiter;
mod repo;

pub use http::router;
pub use limiter::{InFlightPermit, InFlightRejection, KeyRateLimiter, UserInFlightLimiter};
pub use repo::VirtualKeyDto;

use std::collections::HashMap;

use sqlx::{SqliteConnection, SqlitePool};

pub(crate) use domain::{QuotaRejection, check_two_tier_quota, is_model_allowed};
pub(crate) use repo::{AuthenticatedVirtualKey, KeyAuthError};

/// Narrow read-only query for `/api/bootstrap`: counts active (enabled and non-expired)
/// virtual sub-keys owned by `user_id`.
pub(crate) async fn count_active_keys_for_user(
    reader: &SqlitePool,
    user_id: &str,
    now_ms: i64,
) -> Result<i64, sqlx::Error> {
    repo::count_active_keys_for_user(reader, user_id, now_ms).await
}

pub(crate) async fn count_active_keys_by_users(
    reader: &SqlitePool,
    now_ms: i64,
) -> Result<HashMap<String, i64>, sqlx::Error> {
    repo::count_active_keys_by_users(reader, now_ms).await
}

pub(crate) async fn authenticate_bearer_key(
    reader: &SqlitePool,
    raw_key: &str,
    now_ms: i64,
) -> Result<AuthenticatedVirtualKey, KeyAuthError> {
    repo::authenticate_bearer_key(reader, raw_key, now_ms).await
}

pub(crate) async fn authenticate_owned_bearer_key(
    reader: &SqlitePool,
    user_id: &str,
    raw_key: &str,
    now_ms: i64,
) -> Result<AuthenticatedVirtualKey, KeyAuthError> {
    repo::authenticate_owned_bearer_key(reader, user_id, raw_key, now_ms).await
}

pub(crate) async fn authenticate_owned_key_by_id(
    reader: &SqlitePool,
    user_id: &str,
    key_id: &str,
    now_ms: i64,
) -> Result<AuthenticatedVirtualKey, KeyAuthError> {
    repo::authenticate_owned_key_by_id(reader, user_id, key_id, now_ms).await
}

pub(crate) async fn record_key_spend_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
    cost_nano_usd: i64,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    repo::record_key_spend_in_tx(conn, key_id, cost_nano_usd, now_ms).await
}

pub(crate) async fn virtual_key_exists_in_tx(
    conn: &mut SqliteConnection,
    key_id: &str,
) -> Result<bool, sqlx::Error> {
    repo::virtual_key_exists_in_tx(conn, key_id).await
}
