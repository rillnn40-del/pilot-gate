use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};

use rand::Rng as _;
use serde::{Deserialize, Serialize};
use sqlx::{Row, SqliteConnection, SqlitePool};

use super::domain::{LedgerKind, ValidatedCreateRedemptions, generate_redemption_code};
use crate::features::auth::{self, AdminUserDto};
use crate::shared::db::DbPools;
use crate::shared::error::ApiError;

const MAX_CODE_COLLISION_RETRIES: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct LedgerEntryDto {
    pub id: String,
    pub kind: LedgerKind,
    pub delta_nano_usd: i64,
    pub balance_after_nano_usd: i64,
    pub ref_id: Option<String>,
    pub note: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct RedemptionCodeDto {
    pub code: String,
    pub amount_nano_usd: i64,
    pub batch_tag: String,
    pub created_by: String,
    pub redeemed_by: Option<String>,
    pub redeemed_at_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
    pub revoked_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RedemptionsSummary {
    pub total_redemptions: i64,
    pub unredeemed_total_nano_usd: i64,
}

#[derive(Debug, Clone)]
pub(super) struct RedeemedOutcome {
    pub redeemed_nano_usd: i64,
    pub balance_nano_usd: i64,
    pub ledger_item: LedgerEntryDto,
}

static LEDGER_ID_SEQ: AtomicU64 = AtomicU64::new(1);

fn generate_ledger_id() -> String {
    let seq = LEDGER_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut bytes = [0_u8; 4];
    rand::rng().fill(&mut bytes);
    format!("ldg_{seq:016x}_{}", hex::encode(bytes))
}

pub(super) async fn redeem_code(
    db: &DbPools,
    user_id: &str,
    normalized_code: &str,
    now_ms: i64,
) -> Result<RedeemedOutcome, ApiError> {
    let mut tx = db.begin_immediate().await?;
    let ledger_id = generate_ledger_id();

    let maybe_row = sqlx::query(
        "SELECT amount_nano_usd, batch_tag, redeemed_by, expires_at_ms, revoked_at_ms
         FROM redemption_codes
         WHERE code = ?",
    )
    .bind(normalized_code)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = maybe_row else {
        return Err(
            ApiError::code_invalid("redemption code does not exist or has expired")
                .with_field("code", "redemption code is invalid or expired"),
        );
    };

    let redeemed_by: Option<String> = row.try_get("redeemed_by")?;
    if redeemed_by.is_some() {
        return Err(ApiError::conflict_already_used(
            "redemption code has already been used",
        ));
    }

    let revoked_at_ms: Option<i64> = row.try_get("revoked_at_ms")?;
    if revoked_at_ms.is_some() {
        return Err(ApiError::code_invalid("redemption code has been revoked")
            .with_field("code", "redemption code has been revoked"));
    }

    let expires_at_ms: Option<i64> = row.try_get("expires_at_ms")?;
    if expires_at_ms.is_some_and(|exp| exp <= now_ms) {
        return Err(ApiError::code_invalid("redemption code has expired")
            .with_field("code", "redemption code has expired"));
    }

    let amount_nano_usd: i64 = row.try_get("amount_nano_usd")?;
    let batch_tag: String = row.try_get("batch_tag")?;

    let claim_res = sqlx::query(
        "UPDATE redemption_codes
         SET redeemed_by = ?, redeemed_at_ms = ?
         WHERE code = ?
           AND redeemed_by IS NULL
           AND revoked_at_ms IS NULL
           AND (expires_at_ms IS NULL OR expires_at_ms > ?)",
    )
    .bind(user_id)
    .bind(now_ms)
    .bind(normalized_code)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    if claim_res.rows_affected() != 1 {
        return Err(ApiError::conflict_already_used(
            "redemption code has already been used",
        ));
    }

    let updated_user =
        auth::apply_balance_delta_in_tx(&mut tx, user_id, amount_nano_usd, now_ms).await?;

    let note = if batch_tag.is_empty() {
        format!("兑换码核销 ({normalized_code})")
    } else {
        format!("兑换码核销 ({batch_tag})")
    };
    let ref_id = Some(normalized_code.to_string());

    sqlx::query(
        "INSERT INTO wallet_ledger (id, user_id, kind, delta_nano_usd, balance_after_nano_usd, ref_id, note, created_at_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&ledger_id)
    .bind(user_id)
    .bind(LedgerKind::Redeem.as_str())
    .bind(amount_nano_usd)
    .bind(updated_user.balance_nano_usd)
    .bind(&ref_id)
    .bind(&note)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    let ledger_item = LedgerEntryDto {
        id: ledger_id,
        kind: LedgerKind::Redeem,
        delta_nano_usd: amount_nano_usd,
        balance_after_nano_usd: updated_user.balance_nano_usd,
        ref_id,
        note,
        created_at_ms: now_ms,
    };

    Ok(RedeemedOutcome {
        redeemed_nano_usd: amount_nano_usd,
        balance_nano_usd: updated_user.balance_nano_usd,
        ledger_item,
    })
}

pub(super) async fn admin_adjust_user_balance(
    db: &DbPools,
    actor_admin_id: &str,
    target_user_id: &str,
    delta_nano_usd: i64,
    note: &str,
    now_ms: i64,
) -> Result<AdminUserDto, ApiError> {
    let mut tx = db.begin_immediate().await?;
    let ledger_id = generate_ledger_id();
    let updated_user =
        auth::apply_balance_delta_in_tx(&mut tx, target_user_id, delta_nano_usd, now_ms).await?;

    sqlx::query(
        "INSERT INTO wallet_ledger (id, user_id, kind, delta_nano_usd, balance_after_nano_usd, ref_id, note, created_at_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&ledger_id)
    .bind(target_user_id)
    .bind(LedgerKind::AdminAdjust.as_str())
    .bind(delta_nano_usd)
    .bind(updated_user.balance_nano_usd)
    .bind(actor_admin_id)
    .bind(note)
    .bind(now_ms)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;
    Ok(updated_user)
}

pub(super) async fn sum_user_redeemed_nano_usd(
    reader: &SqlitePool,
    user_id: &str,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT COALESCE(SUM(delta_nano_usd), 0)
         FROM wallet_ledger
         WHERE user_id = ?
           AND kind = 'redeem'",
    )
    .bind(user_id)
    .fetch_one(reader)
    .await
}

pub(super) async fn list_user_recent_ledger(
    reader: &SqlitePool,
    user_id: &str,
    limit: i64,
) -> Result<Vec<LedgerEntryDto>, ApiError> {
    let rows = sqlx::query(
        "SELECT id, kind, delta_nano_usd, balance_after_nano_usd, ref_id, note, created_at_ms
         FROM wallet_ledger
         WHERE user_id = ?
         ORDER BY created_at_ms DESC, id DESC
         LIMIT ?",
    )
    .bind(user_id)
    .bind(limit)
    .fetch_all(reader)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let kind_str: String = row.try_get("kind")?;
        let kind = LedgerKind::parse(&kind_str)
            .ok_or_else(|| ApiError::internal("corrupt wallet ledger kind"))?;
        out.push(LedgerEntryDto {
            id: row.try_get("id")?,
            kind,
            delta_nano_usd: row.try_get("delta_nano_usd")?,
            balance_after_nano_usd: row.try_get("balance_after_nano_usd")?,
            ref_id: row.try_get("ref_id")?,
            note: row.try_get("note")?,
            created_at_ms: row.try_get("created_at_ms")?,
        });
    }
    Ok(out)
}

pub(super) async fn issue_redemption_codes(
    db: &DbPools,
    created_by: &str,
    spec: &ValidatedCreateRedemptions,
    now_ms: i64,
) -> Result<Vec<RedemptionCodeDto>, ApiError> {
    let mut candidates = Vec::with_capacity(spec.count);
    let mut seen = HashSet::with_capacity(spec.count);
    while candidates.len() < spec.count {
        let candidate = generate_redemption_code();
        if seen.insert(candidate.clone()) {
            candidates.push(candidate);
        }
    }

    let mut tx = db.begin_immediate().await?;
    let mut created = Vec::with_capacity(spec.count);

    for initial_code in candidates {
        let mut chosen_code = initial_code;
        let mut inserted = false;
        for _ in 0..MAX_CODE_COLLISION_RETRIES {
            let res = sqlx::query(
                "INSERT OR IGNORE INTO redemption_codes
                 (code, amount_nano_usd, batch_tag, created_by, redeemed_by, redeemed_at_ms, expires_at_ms, created_at_ms)
                 VALUES (?, ?, ?, ?, NULL, NULL, ?, ?)",
            )
            .bind(&chosen_code)
            .bind(spec.amount_nano_usd)
            .bind(&spec.batch_tag)
            .bind(created_by)
            .bind(spec.expires_at_ms)
            .bind(now_ms)
            .execute(&mut *tx)
            .await?;

            if res.rows_affected() == 1 {
                inserted = true;
                break;
            }
            loop {
                let fresh = generate_redemption_code();
                if seen.insert(fresh.clone()) {
                    chosen_code = fresh;
                    break;
                }
            }
        }

        if !inserted {
            return Err(ApiError::internal(
                "failed to allocate unique redemption code",
            ));
        }

        created.push(RedemptionCodeDto {
            code: chosen_code,
            amount_nano_usd: spec.amount_nano_usd,
            batch_tag: spec.batch_tag.clone(),
            created_by: created_by.to_string(),
            redeemed_by: None,
            redeemed_at_ms: None,
            expires_at_ms: spec.expires_at_ms,
            revoked_at_ms: None,
            created_at_ms: now_ms,
        });
    }

    tx.commit().await?;
    Ok(created)
}

pub(super) async fn list_redemption_codes_bounded(
    reader: &SqlitePool,
    limit: i64,
) -> Result<Vec<RedemptionCodeDto>, ApiError> {
    let rows = sqlx::query(
        "SELECT code, amount_nano_usd, batch_tag, created_by, redeemed_by, redeemed_at_ms, expires_at_ms, revoked_at_ms, created_at_ms
         FROM redemption_codes
         ORDER BY created_at_ms DESC, code ASC
         LIMIT ?",
    )
    .bind(limit)
    .fetch_all(reader)
    .await?;

    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        out.push(RedemptionCodeDto {
            code: row.try_get("code")?,
            amount_nano_usd: row.try_get("amount_nano_usd")?,
            batch_tag: row.try_get("batch_tag")?,
            created_by: row.try_get("created_by")?,
            redeemed_by: row.try_get("redeemed_by")?,
            redeemed_at_ms: row.try_get("redeemed_at_ms")?,
            expires_at_ms: row.try_get("expires_at_ms")?,
            revoked_at_ms: row.try_get("revoked_at_ms")?,
            created_at_ms: row.try_get("created_at_ms")?,
        });
    }
    Ok(out)
}

pub(super) async fn revoke_redemption_code(
    db: &DbPools,
    normalized_code: &str,
    now_ms: i64,
) -> Result<RedemptionCodeDto, ApiError> {
    let mut tx = db.begin_immediate().await?;

    let maybe_row = sqlx::query(
        "SELECT code, amount_nano_usd, batch_tag, created_by, redeemed_by, redeemed_at_ms, expires_at_ms, revoked_at_ms, created_at_ms
         FROM redemption_codes
         WHERE code = ?",
    )
    .bind(normalized_code)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(row) = maybe_row else {
        return Err(ApiError::not_found("redemption code not found"));
    };

    let redeemed_by: Option<String> = row.try_get("redeemed_by")?;
    if redeemed_by.is_some() {
        return Err(ApiError::conflict_already_used(
            "redemption code has already been used",
        ));
    }

    let existing_revoked: Option<i64> = row.try_get("revoked_at_ms")?;
    let effective_revoked = match existing_revoked {
        Some(ts) => ts,
        None => {
            sqlx::query(
                "UPDATE redemption_codes
                 SET revoked_at_ms = ?
                 WHERE code = ? AND redeemed_by IS NULL",
            )
            .bind(now_ms)
            .bind(normalized_code)
            .execute(&mut *tx)
            .await?;
            now_ms
        }
    };

    let dto = RedemptionCodeDto {
        code: row.try_get("code")?,
        amount_nano_usd: row.try_get("amount_nano_usd")?,
        batch_tag: row.try_get("batch_tag")?,
        created_by: row.try_get("created_by")?,
        redeemed_by: None,
        redeemed_at_ms: row.try_get("redeemed_at_ms")?,
        expires_at_ms: row.try_get("expires_at_ms")?,
        revoked_at_ms: Some(effective_revoked),
        created_at_ms: row.try_get("created_at_ms")?,
    };
    tx.commit().await?;
    Ok(dto)
}

pub(super) async fn summarize_redemption_codes(
    reader: &SqlitePool,
    now_ms: i64,
) -> Result<RedemptionsSummary, ApiError> {
    let row = sqlx::query(
        "SELECT COUNT(*) AS total_redemptions,
                COALESCE(SUM(CASE
                    WHEN redeemed_by IS NULL
                     AND revoked_at_ms IS NULL
                     AND (expires_at_ms IS NULL OR expires_at_ms > ?)
                    THEN amount_nano_usd ELSE 0 END), 0) AS unredeemed_total_nano_usd
         FROM redemption_codes",
    )
    .bind(now_ms)
    .fetch_one(reader)
    .await?;

    Ok(RedemptionsSummary {
        total_redemptions: row.try_get("total_redemptions")?,
        unredeemed_total_nano_usd: row.try_get("unredeemed_total_nano_usd")?,
    })
}

pub(super) async fn append_usage_charge_in_tx(
    conn: &mut SqliteConnection,
    user_id: &str,
    cost_nano_usd: i64,
    balance_after_nano_usd: i64,
    usage_log_id: &str,
    model: &str,
    now_ms: i64,
) -> Result<(), sqlx::Error> {
    if cost_nano_usd <= 0 {
        return Ok(());
    }

    let ledger_id = generate_ledger_id();
    let delta_nano_usd = cost_nano_usd.saturating_neg();
    let note = format!("API 调用扣费 ({model})");

    sqlx::query(
        "INSERT INTO wallet_ledger (id, user_id, kind, delta_nano_usd, balance_after_nano_usd, ref_id, note, created_at_ms)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&ledger_id)
    .bind(user_id)
    .bind(LedgerKind::UsageCharge.as_str())
    .bind(delta_nano_usd)
    .bind(balance_after_nano_usd)
    .bind(usage_log_id)
    .bind(&note)
    .bind(now_ms)
    .execute(&mut *conn)
    .await?;

    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn append_usage_charge_in_tx_writes_negative_delta_and_skips_zero_cost() {
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();

        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES ('u_charge', 'charge@pilot.local', 'Charge User', 'h', 'user', 'active', 100000, 100, 100)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        // Zero and negative costs MUST be no-ops
        let mut tx = db.begin_immediate().await.unwrap();
        append_usage_charge_in_tx(
            &mut tx,
            "u_charge",
            0,
            100_000,
            "ulg_zero",
            "gpt-4o-mini",
            200,
        )
        .await
        .unwrap();
        append_usage_charge_in_tx(
            &mut tx,
            "u_charge",
            -10,
            100_000,
            "ulg_neg",
            "gpt-4o-mini",
            201,
        )
        .await
        .unwrap();
        append_usage_charge_in_tx(
            &mut tx,
            "u_charge",
            45_600,
            54_400,
            "ulg_paid",
            "gpt-4o-mini",
            205,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let ledger = list_user_recent_ledger(&db.reader, "u_charge", 50)
            .await
            .unwrap();
        assert_eq!(ledger.len(), 1);
        assert_eq!(ledger[0].kind, LedgerKind::UsageCharge);
        assert_eq!(ledger[0].delta_nano_usd, -45_600);
        assert_eq!(ledger[0].balance_after_nano_usd, 54_400);
        assert_eq!(ledger[0].ref_id.as_deref(), Some("ulg_paid"));
        assert!(ledger[0].note.contains("gpt-4o-mini"));
        assert_eq!(ledger[0].created_at_ms, 205);

        db.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn ledger_queries_order_by_created_at_desc_id_desc_and_sum_only_redeems() {
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();

        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES ('u_admin', 'admin@pilot.local', 'Admin', 'h', 'admin', 'active', 0, 100, 100),
                    ('u_1', 'u1@pilot.local', 'U1', 'h', 'user', 'active', 0, 100, 100)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO wallet_ledger (id, user_id, kind, delta_nano_usd, balance_after_nano_usd, ref_id, note, created_at_ms)
             VALUES ('ldg_a', 'u_1', 'redeem', 5000, 5000, 'RDM-AAAA-1111', 'r1', 1000),
                    ('ldg_b', 'u_1', 'redeem', 7000, 12000, 'RDM-BBBB-2222', 'r2', 2000),
                    ('ldg_z', 'u_1', 'admin_adjust', 3000, 15000, 'u_admin', 'adj', 2000),
                    ('ldg_c', 'u_1', 'usage_charge', -1200, 13800, 'ulg_1', 'use', 3000)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        let total_redeemed = sum_user_redeemed_nano_usd(&db.reader, "u_1").await.unwrap();
        assert_eq!(total_redeemed, 12_000);

        let entries = list_user_recent_ledger(&db.reader, "u_1", 10)
            .await
            .unwrap();
        let ids: Vec<&str> = entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["ldg_c", "ldg_z", "ldg_b", "ldg_a"]);

        db.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn same_millisecond_ledger_commits_always_sort_newest_first() {
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("ledger_order.db");
        let db = DbPools::connect(&format!("sqlite://{}", db_path.display()))
            .await
            .unwrap();
        db.run_migrations().await.unwrap();

        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES ('u_admin', 'admin@pilot.local', 'Admin', 'h', 'admin', 'active', 0, 100, 100),
                    ('u_1', 'u1@pilot.local', 'U1', 'h', 'user', 'active', 0, 100, 100)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        for seq in 0..32_i64 {
            admin_adjust_user_balance(
                &db,
                "u_admin",
                "u_1",
                1_000,
                &format!("adj_{seq:02}"),
                5_000,
            )
            .await
            .unwrap();
        }

        let entries = list_user_recent_ledger(&db.reader, "u_1", 50)
            .await
            .unwrap();
        let notes: Vec<String> = entries.into_iter().map(|e| e.note).collect();
        let expected: Vec<String> = (0..32_i64).rev().map(|s| format!("adj_{s:02}")).collect();
        assert_eq!(notes, expected);

        db.shutdown().await.unwrap();
    }
}
