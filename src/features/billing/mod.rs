//! Wallet ledger, atomic redemption code consumption, and tenant balance governance.
//! Sole owner of `redemption_codes` and `wallet_ledger` SQLite tables.

mod domain;
mod http;
mod repo;

pub use http::router;

use sqlx::SqliteConnection;

/// Narrow cross-slice write helper for `/v1/chat/completions` & Playground settlement:
/// appends a `usage_charge` ledger row inside the caller's `BEGIN IMMEDIATE` transaction when
/// `cost_nano_usd > 0`.
pub(crate) async fn append_usage_charge_in_tx(
    conn: &mut SqliteConnection,
    user_id: &str,
    cost_nano_usd: i64,
    balance_after_nano_usd: i64,
    usage_log_id: &str,
    model: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    repo::append_usage_charge_in_tx(
        conn,
        user_id,
        cost_nano_usd,
        balance_after_nano_usd,
        usage_log_id,
        model,
        now_ms,
    )
    .await
}
