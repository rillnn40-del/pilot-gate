//! Sole owner of the `usage_logs` SQLite table.
//!
//! Hard Invariant #2 & #4:
//! - Reads run against the `query_only=ON` reader pool; writes run inside `< 5ms` `BEGIN IMMEDIATE`
//!   transactions via `&mut SqliteConnection`.
//! - `usage_logs` stores strictly redacted metadata; zero prompt or completion text ever touches disk.

use sqlx::sqlite::SqliteRow;
use sqlx::{QueryBuilder, Row, Sqlite, SqliteConnection, SqlitePool};

use super::domain::{
    LIVE_RECENT_EVENTS_LIMIT, LiveEventDto, LogCursor, LogStatusFilter, RecordedLiveRequest,
    TodayUsageSummary, UsageLogDto, User24hAndBuckets, WalletBucketDto, escape_sqlite_like,
    format_log_cursor, is_usage_error, utc_month_day_label,
};
use crate::shared::db::DbPools;
use crate::shared::error::ApiError;

pub(super) async fn prune_expired_usage_logs_batch(
    db: &DbPools,
    cutoff_ms: i64,
    batch_limit: u32,
) -> Result<u64, ApiError> {
    if batch_limit == 0 {
        return Ok(0);
    }
    let limit = i64::from(batch_limit);
    let mut tx = db.begin_immediate().await?;
    let res = sqlx::query(
        "DELETE FROM usage_logs
         WHERE id IN (
             SELECT id FROM usage_logs WHERE created_at_ms < ? ORDER BY created_at_ms ASC LIMIT ?
         )",
    )
    .bind(cutoff_ms)
    .bind(limit)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(res.rows_affected())
}

#[derive(Debug, Clone)]
pub(crate) struct NewUsageLog {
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

#[derive(Debug, Clone)]
pub(super) struct LogsQuerySpec {
    pub user_id_filter: Option<String>,
    pub status: LogStatusFilter,
    pub model: Option<String>,
    pub search_q: Option<String>,
    pub cursor: Option<LogCursor>,
    pub limit: usize,
}

/// Narrow cross-slice write helper for Slice 5 (`proxy`) & Slice 6 (`playground`):
/// inserts a strictly metadata-only row into `usage_logs` (NO prompt or completion text).
pub(crate) async fn insert_usage_log_in_tx(
    conn: &mut SqliteConnection,
    log: &NewUsageLog,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO usage_logs (
            id, request_id, user_id, virtual_key_id, virtual_key_mask,
            channel_id, channel_name, model, is_stream, status_code, error_code,
            prompt_tokens, cached_tokens, completion_tokens, is_estimated_usage, cost_nano_usd,
            ttft_ms, duration_ms, failover_attempts, created_at_ms
        ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&log.id)
    .bind(&log.request_id)
    .bind(&log.user_id)
    .bind(&log.virtual_key_id)
    .bind(&log.virtual_key_mask)
    .bind(&log.channel_id)
    .bind(&log.channel_name)
    .bind(&log.model)
    .bind(i64::from(log.is_stream))
    .bind(log.status_code)
    .bind(&log.error_code)
    .bind(log.prompt_tokens)
    .bind(log.cached_tokens)
    .bind(log.completion_tokens)
    .bind(i64::from(log.is_estimated_usage))
    .bind(log.cost_nano_usd)
    .bind(log.ttft_ms)
    .bind(log.duration_ms)
    .bind(log.failover_attempts)
    .bind(log.created_at_ms)
    .execute(conn)
    .await?;
    Ok(())
}

/// Narrow read-only query for `/api/bootstrap`: aggregates `cost_nano_usd` and request count
/// for `user_id` since `day_start_ms` (UTC midnight).
pub(crate) async fn summarize_user_today_usage(
    reader: &SqlitePool,
    user_id: &str,
    day_start_ms: i64,
) -> Result<TodayUsageSummary, sqlx::Error> {
    let row = sqlx::query(
        "SELECT COALESCE(SUM(cost_nano_usd), 0) AS today_spend_nano_usd,
                COUNT(*) AS today_requests
         FROM usage_logs
         WHERE user_id = ?
           AND created_at_ms >= ?",
    )
    .bind(user_id)
    .bind(day_start_ms)
    .fetch_one(reader)
    .await?;

    Ok(TodayUsageSummary {
        today_spend_nano_usd: row.try_get("today_spend_nano_usd")?,
        today_requests: row.try_get("today_requests")?,
    })
}

/// Narrow read-only query for Slice 2 `/api/wallet/overview`: aggregates rolling 24h spend and
/// fixed 14-day UTC buckets from `usage_logs`.
pub(crate) async fn summarize_user_24h_and_14d_buckets(
    reader: &SqlitePool,
    user_id: &str,
    now_ms: i64,
) -> Result<User24hAndBuckets, sqlx::Error> {
    const MS_PER_DAY: i64 = 86_400_000;
    let since_24h_ms = now_ms.saturating_sub(MS_PER_DAY);
    let spend_24h_nano_usd: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(cost_nano_usd), 0)
         FROM usage_logs
         WHERE user_id = ?
           AND created_at_ms >= ?",
    )
    .bind(user_id)
    .bind(since_24h_ms)
    .fetch_one(reader)
    .await?;

    let today_start_ms = now_ms.div_euclid(MS_PER_DAY) * MS_PER_DAY;
    let first_bucket_ms = today_start_ms - 13 * MS_PER_DAY;
    let end_exclusive_ms = today_start_ms + MS_PER_DAY;

    let rows = sqlx::query(
        "SELECT CAST((created_at_ms - ?2) / 86400000 AS INTEGER) AS bucket_idx,
                COALESCE(SUM(cost_nano_usd), 0) AS spend_nano_usd,
                COUNT(*) AS requests,
                COALESCE(SUM(CASE
                    WHEN status_code >= 400
                      OR (error_code IS NOT NULL AND error_code != 'CLIENT_DISCONNECTED')
                    THEN 1 ELSE 0
                END), 0) AS failed_requests
         FROM usage_logs
         WHERE user_id = ?1
           AND created_at_ms >= ?2
           AND created_at_ms < ?3
         GROUP BY bucket_idx",
    )
    .bind(user_id)
    .bind(first_bucket_ms)
    .bind(end_exclusive_ms)
    .fetch_all(reader)
    .await?;

    let mut buckets: Vec<WalletBucketDto> = (0..14_i64)
        .map(|idx| {
            let bucket_start_ms = first_bucket_ms + idx * MS_PER_DAY;
            WalletBucketDto {
                bucket_start_ms,
                label: utc_month_day_label(bucket_start_ms),
                spend_nano_usd: 0,
                requests: 0,
                failed_requests: 0,
            }
        })
        .collect();

    for row in rows {
        let idx: i64 = row.try_get("bucket_idx")?;
        if let Ok(u_idx) = usize::try_from(idx)
            && let Some(bucket) = buckets.get_mut(u_idx)
        {
            bucket.spend_nano_usd = row.try_get("spend_nano_usd")?;
            bucket.requests = row.try_get("requests")?;
            bucket.failed_requests = row.try_get("failed_requests")?;
        }
    }

    Ok(User24hAndBuckets {
        spend_24h_nano_usd,
        buckets,
    })
}

fn parse_usage_log_row(row: &SqliteRow) -> Result<UsageLogDto, sqlx::Error> {
    let is_stream_raw: i64 = row.try_get("is_stream")?;
    let is_est_raw: i64 = row.try_get("is_estimated_usage")?;
    Ok(UsageLogDto {
        id: row.try_get("id")?,
        request_id: row.try_get("request_id")?,
        user_id: row.try_get("user_id")?,
        virtual_key_id: row.try_get("virtual_key_id")?,
        virtual_key_mask: row.try_get("virtual_key_mask")?,
        channel_id: row.try_get("channel_id")?,
        channel_name: row.try_get("channel_name")?,
        model: row.try_get("model")?,
        is_stream: is_stream_raw != 0,
        status_code: row.try_get("status_code")?,
        error_code: row.try_get("error_code")?,
        prompt_tokens: row.try_get("prompt_tokens")?,
        cached_tokens: row.try_get("cached_tokens")?,
        completion_tokens: row.try_get("completion_tokens")?,
        is_estimated_usage: is_est_raw != 0,
        cost_nano_usd: row.try_get("cost_nano_usd")?,
        ttft_ms: row.try_get("ttft_ms")?,
        duration_ms: row.try_get("duration_ms")?,
        failover_attempts: row.try_get("failover_attempts")?,
        created_at_ms: row.try_get("created_at_ms")?,
    })
}

/// Executes keyset-paginated (`(created_at_ms, id)` composite index, zero `OFFSET`) log query.
pub(super) async fn query_usage_logs_page(
    reader: &SqlitePool,
    spec: &LogsQuerySpec,
) -> Result<(Vec<UsageLogDto>, Option<String>), ApiError> {
    let mut qb: QueryBuilder<Sqlite> = QueryBuilder::new(
        "SELECT id, request_id, user_id, virtual_key_id, virtual_key_mask,
                channel_id, channel_name, model, is_stream, status_code, error_code,
                prompt_tokens, cached_tokens, completion_tokens, is_estimated_usage, cost_nano_usd,
                ttft_ms, duration_ms, failover_attempts, created_at_ms
         FROM usage_logs
         WHERE 1 = 1",
    );

    if let Some(uid) = &spec.user_id_filter {
        qb.push(" AND user_id = ");
        qb.push_bind(uid.clone());
    }

    match spec.status {
        LogStatusFilter::All => {}
        LogStatusFilter::Ok => {
            qb.push(
                " AND status_code < 400 AND (error_code IS NULL OR error_code = 'CLIENT_DISCONNECTED')",
            );
        }
        LogStatusFilter::Error => {
            qb.push(
                " AND (status_code >= 400 OR (error_code IS NOT NULL AND error_code != 'CLIENT_DISCONNECTED'))",
            );
        }
    }

    if let Some(model) = &spec.model {
        qb.push(" AND model = ");
        qb.push_bind(model.clone());
    }

    if let Some(q) = &spec.search_q {
        let escaped = escape_sqlite_like(&q.to_lowercase());
        let like_pattern = format!("%{escaped}%");
        qb.push(" AND (LOWER(model) LIKE ");
        qb.push_bind(like_pattern.clone());
        qb.push(r" ESCAPE '\' OR LOWER(virtual_key_mask) LIKE ");
        qb.push_bind(like_pattern.clone());
        qb.push(r" ESCAPE '\' OR LOWER(request_id) LIKE ");
        qb.push_bind(like_pattern);
        qb.push(r" ESCAPE '\')");
    }

    if let Some(cursor) = &spec.cursor {
        qb.push(" AND (created_at_ms < ");
        qb.push_bind(cursor.created_at_ms);
        qb.push(" OR (created_at_ms = ");
        qb.push_bind(cursor.created_at_ms);
        qb.push(" AND id < ");
        qb.push_bind(cursor.id.clone());
        qb.push("))");
    }

    let fetch_limit = i64::try_from(spec.limit.saturating_add(1)).unwrap_or(101);
    qb.push(" ORDER BY created_at_ms DESC, id DESC LIMIT ");
    qb.push_bind(fetch_limit);

    let rows: Vec<SqliteRow> = qb.build().fetch_all(reader).await?;
    let mut items = Vec::with_capacity(rows.len().min(spec.limit));
    for row in rows {
        items.push(parse_usage_log_row(&row)?);
    }

    let has_more = items.len() > spec.limit;
    if has_more {
        items.truncate(spec.limit);
    }

    let next_cursor = if has_more {
        items
            .last()
            .map(|last| format_log_cursor(last.created_at_ms, &last.id))
    } else {
        None
    };

    Ok((items, next_cursor))
}

fn parse_live_row(row: &SqliteRow) -> Result<RecordedLiveRequest, sqlx::Error> {
    let prompt_tokens: i64 = row.try_get("prompt_tokens")?;
    let completion_tokens: i64 = row.try_get("completion_tokens")?;
    let status_code: i64 = row.try_get("status_code")?;
    let error_code: Option<String> = row.try_get("error_code")?;
    Ok(RecordedLiveRequest {
        event: LiveEventDto {
            id: row.try_get("id")?,
            request_id: row.try_get("request_id")?,
            model: row.try_get("model")?,
            virtual_key_mask: row.try_get("virtual_key_mask")?,
            channel_name: row.try_get("channel_name")?,
            status_code,
            duration_ms: row.try_get("duration_ms")?,
            cost_nano_usd: row.try_get("cost_nano_usd")?,
            created_at_ms: row.try_get("created_at_ms")?,
        },
        total_tokens: prompt_tokens.saturating_add(completion_tokens).max(0),
        is_error: is_usage_error(status_code, error_code.as_deref()),
    })
}

/// Loads recent `usage_logs` rows for `/admin/live/sse` initial `meta` frame:
/// fetches all rows within `created_at_ms >= since_ms` (for exact 30s bucket counts) plus
/// up to 20 most recent rows overall if traffic was quiet during the last 30s.
pub(super) async fn load_recent_live_requests(
    reader: &SqlitePool,
    since_ms: i64,
) -> Result<Vec<RecordedLiveRequest>, sqlx::Error> {
    let window_rows = sqlx::query(
        "SELECT id, request_id, model, virtual_key_mask, channel_name,
                status_code, error_code, duration_ms, cost_nano_usd, created_at_ms,
                prompt_tokens, completion_tokens
         FROM usage_logs
         WHERE created_at_ms >= ?
         ORDER BY created_at_ms DESC, id DESC",
    )
    .bind(since_ms)
    .fetch_all(reader)
    .await?;

    let mut out = Vec::with_capacity(window_rows.len().max(LIVE_RECENT_EVENTS_LIMIT));
    for row in &window_rows {
        out.push(parse_live_row(row)?);
    }

    if out.len() < LIVE_RECENT_EVENTS_LIMIT {
        let recent_limit = i64::try_from(LIVE_RECENT_EVENTS_LIMIT).unwrap_or(20);
        let tail_rows = sqlx::query(
            "SELECT id, request_id, model, virtual_key_mask, channel_name,
                    status_code, error_code, duration_ms, cost_nano_usd, created_at_ms,
                    prompt_tokens, completion_tokens
             FROM usage_logs
             ORDER BY created_at_ms DESC, id DESC
             LIMIT ?",
        )
        .bind(recent_limit)
        .fetch_all(reader)
        .await?;
        for row in &tail_rows {
            out.push(parse_live_row(row)?);
        }
    }

    Ok(out)
}
