//! Keyset-paginated usage logs, 7-state Playground stream, and 1Hz admin live SSE.
//! Sole owner of the `usage_logs` SQLite table.

mod domain;
mod http;
mod repo;

use tokio_stream as _;

pub use domain::{
    ListLogsResponse, LiveEventDto, LiveMetaEvent, LiveTickEvent, LiveTrafficBucketDto,
    LiveTrafficHub, UsageLogDto, WalletBucketDto,
};
pub use http::router;

use crate::shared::db::DbPools;
use crate::shared::error::ApiError;

pub async fn prune_expired_usage_logs_batch(
    db: &DbPools,
    cutoff_ms: i64,
    batch_limit: u32,
) -> Result<u64, ApiError> {
    repo::prune_expired_usage_logs_batch(db, cutoff_ms, batch_limit).await
}

#[cfg(test)]
pub(crate) use domain::TodayUsageSummary;
pub(crate) use domain::{RecordedLiveRequest, is_usage_error};
pub(crate) use repo::{
    NewUsageLog, insert_usage_log_in_tx, summarize_user_24h_and_14d_buckets,
    summarize_user_today_usage,
};

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use serde_json::Value;

    use super::domain::{
        LiveWindowAggregator, LogStatusFilter, clamp_logs_limit, encode_playground_sse_frame,
        escape_sqlite_like, parse_log_cursor, parse_status_filter, utc_hms_label,
    };
    use super::repo::{LogsQuerySpec, query_usage_logs_page};
    use super::*;
    use crate::features::proxy::PlaygroundStreamEvent;
    use crate::shared::db::DbPools;

    #[test]
    fn cursor_parser_and_like_escape_handle_edge_cases() {
        let valid = parse_log_cursor("1760000000500:ulg_abc123").unwrap();
        assert_eq!(valid.created_at_ms, 1_760_000_000_500);
        assert_eq!(valid.id, "ulg_abc123");

        for bad in [
            "",
            "no_colon",
            "abc:ulg_1",
            "-5:ulg_1",
            "100:",
            "100: ",
            " 100:ulg_1",
        ] {
            assert!(
                parse_log_cursor(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }

        assert_eq!(clamp_logs_limit(None), 50);
        assert_eq!(clamp_logs_limit(Some(0)), 1);
        assert_eq!(clamp_logs_limit(Some(-10)), 1);
        assert_eq!(clamp_logs_limit(Some(25)), 25);
        assert_eq!(clamp_logs_limit(Some(999)), 100);

        assert_eq!(parse_status_filter(None).unwrap(), LogStatusFilter::All);
        assert_eq!(
            parse_status_filter(Some("all")).unwrap(),
            LogStatusFilter::All
        );
        assert_eq!(
            parse_status_filter(Some("ok")).unwrap(),
            LogStatusFilter::Ok
        );
        assert_eq!(
            parse_status_filter(Some("error")).unwrap(),
            LogStatusFilter::Error
        );
        assert!(parse_status_filter(Some("bad")).is_err());

        assert_eq!(escape_sqlite_like(r"100%_test\raw"), r"100\%\_test\\raw");
        assert_eq!(utc_hms_label(0), "00:00:00");
        assert_eq!(utc_hms_label(3_661), "01:01:01");
        assert_eq!(utc_hms_label(86_399), "23:59:59");
    }

    #[test]
    fn playground_sse_encoder_emits_flat_camel_case_json_without_enum_wrapper() {
        let (ev_meta, data_meta) = encode_playground_sse_frame(PlaygroundStreamEvent::Meta {
            request_id: "req_1".to_string(),
            server_now_ms: 1_760_000_000_000,
            model: "deepseek-v3".to_string(),
            key_mask: "sk-pilot-1111...2222".to_string(),
        });
        assert_eq!(ev_meta, "meta");
        let meta_val: Value = serde_json::from_str(&data_meta).unwrap();
        assert_eq!(meta_val["requestId"], "req_1");
        assert_eq!(meta_val["model"], "deepseek-v3");
        assert!(meta_val.get("meta").is_none());

        let (ev_delta, data_delta) = encode_playground_sse_frame(PlaygroundStreamEvent::Delta {
            content: Some("Hello".to_string()),
            reasoning: None,
        });
        assert_eq!(ev_delta, "delta");
        let delta_val: Value = serde_json::from_str(&data_delta).unwrap();
        assert_eq!(delta_val["content"], "Hello");
        assert!(delta_val.get("reasoning").is_none());

        let (ev_done, data_done) = encode_playground_sse_frame(PlaygroundStreamEvent::Done {
            ttft_ms: 85,
            duration_ms: 410,
            prompt_tokens: 18,
            cached_tokens: 10,
            completion_tokens: 42,
            is_estimated_usage: false,
            cost_nano_usd: 12_345,
            tps: f64::NAN, // Non-finite must be sanitized to 0.0
            balance_after_nano_usd: 999_000,
        });
        assert_eq!(ev_done, "done");
        let done_val: Value = serde_json::from_str(&data_done).unwrap();
        assert_eq!(done_val["costNanoUsd"], 12_345);
        assert_eq!(done_val["cachedTokens"], 10);
        assert_eq!(done_val["tps"], 0.0);

        let (ev_err, data_err) = encode_playground_sse_frame(PlaygroundStreamEvent::Error {
            status: 429,
            code: "RATE_LIMITED".to_string(),
            message: "Slow down".to_string(),
            retry_after_sec: Some(9),
        });
        assert_eq!(ev_err, "error");
        let err_val: Value = serde_json::from_str(&data_err).unwrap();
        assert_eq!(err_val["code"], "RATE_LIMITED");
        assert_eq!(err_val["status"], 429);
        assert_eq!(err_val["retryAfterSec"], 9);
    }

    #[test]
    fn live_window_aggregator_deduplicates_snapshot_and_accumulates_same_second_ticks() {
        let now_ms = 1_760_000_030_500_i64; // second = 1_760_000_030
        let sample = RecordedLiveRequest {
            event: LiveEventDto {
                id: "ulg_dup_1".to_string(),
                request_id: "req_dup_1".to_string(),
                model: "gpt-4o-mini".to_string(),
                virtual_key_mask: "sk-pilot-aaaa...bbbb".to_string(),
                channel_name: Some("Primary".to_string()),
                status_code: 200,
                duration_ms: 120,
                cost_nano_usd: 500,
                created_at_ms: 1_760_000_030_100,
            },
            total_tokens: 60,
            is_error: false,
        };

        let (mut agg, meta) =
            LiveWindowAggregator::from_snapshot(now_ms, vec![sample.clone(), sample.clone()]);
        assert_eq!(meta.buckets.len(), 30);
        assert_eq!(meta.buckets[0].second_epoch, 1_760_000_001);
        assert_eq!(meta.buckets[29].second_epoch, 1_760_000_030);
        assert_eq!(meta.buckets[29].requests, 1);
        assert_eq!(meta.buckets[29].tokens, 60);
        assert_eq!(meta.recent_events.len(), 1);

        // Duplicate event arriving via broadcast receiver is ignored
        assert!(agg.record_live_request(now_ms, sample).is_none());

        // Second distinct event in the same second accumulates into the bucket (does not reset to 1!)
        let second_req = RecordedLiveRequest {
            event: LiveEventDto {
                id: "ulg_new_2".to_string(),
                request_id: "req_new_2".to_string(),
                model: "gpt-4o-mini".to_string(),
                virtual_key_mask: "sk-pilot-aaaa...bbbb".to_string(),
                channel_name: Some("Primary".to_string()),
                status_code: 502,
                duration_ms: 40,
                cost_nano_usd: 0,
                created_at_ms: 1_760_000_030_800,
            },
            total_tokens: 15,
            is_error: true,
        };
        let tick = agg.record_live_request(now_ms, second_req).unwrap();
        assert_eq!(tick.bucket.second_epoch, 1_760_000_030);
        assert_eq!(tick.bucket.requests, 2);
        assert_eq!(tick.bucket.errors, 1);
        assert_eq!(tick.bucket.tokens, 75);
        assert_eq!(tick.latest_event.unwrap().id, "ulg_new_2");

        // Subsequent 1Hz timer tick in same second preserves cumulative bucket counts
        let timer_tick = agg.tick_second(now_ms + 100);
        assert_eq!(timer_tick.bucket.requests, 2);
        assert_eq!(timer_tick.bucket.errors, 1);
        assert_eq!(timer_tick.bucket.tokens, 75);
        assert!(timer_tick.latest_event.is_none());
    }

    #[tokio::test]
    async fn summarizes_today_spend_and_keyset_queries_usage_logs() {
        let db = DbPools::connect("sqlite::memory:").await.unwrap();
        db.run_migrations().await.unwrap();

        sqlx::query(
            "INSERT INTO users (id, email, display_name, password_hash, role, status, balance_nano_usd, created_at_ms, updated_at_ms)
             VALUES ('u1', 'u1@pilot.local', 'U1', 'h', 'user', 'active', 0, 100, 100),
                    ('u2', 'u2@pilot.local', 'U2', 'h', 'user', 'active', 0, 100, 100)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        sqlx::query(
            "INSERT INTO usage_logs (id, request_id, user_id, virtual_key_mask, model, status_code, cost_nano_usd, duration_ms, created_at_ms)
             VALUES ('l1', 'req_1', 'u1', 'sk-pilot-1111...1111', 'gpt-4o-mini', 200, 1500, 120, 999),
                    ('l2', 'req_2', 'u1', 'sk-pilot-1111...1111', 'gpt-4o-mini', 200, 2500, 110, 1000),
                    ('l3', 'req_3', 'u1', 'sk-pilot-1111...1111', 'gpt-4o-mini', 502, 0, 40, 1500),
                    ('l4', 'req_4', 'u2', 'sk-pilot-2222...2222', 'gpt-4o-mini', 200, 9000, 80, 1200)",
        )
        .execute(&db.writer)
        .await
        .unwrap();

        let u1_summary = summarize_user_today_usage(&db.reader, "u1", 1000)
            .await
            .unwrap();
        assert_eq!(
            u1_summary,
            TodayUsageSummary {
                today_spend_nano_usd: 2500,
                today_requests: 2,
            }
        );

        let (page1, next1) = query_usage_logs_page(
            &db.reader,
            &LogsQuerySpec {
                user_id_filter: Some("u1".to_string()),
                status: LogStatusFilter::All,
                model: None,
                search_q: None,
                cursor: None,
                limit: 2,
            },
        )
        .await
        .unwrap();
        assert_eq!(page1.len(), 2);
        assert_eq!(page1[0].id, "l3");
        assert_eq!(page1[1].id, "l2");
        assert_eq!(next1.as_deref(), Some("1000:l2"));

        // Verify SQL GROUP BY 14-day bucket boundaries and error classification
        let day_ms = 86_400_000_i64;
        let today_start = 20 * day_ms;
        let first_bucket = today_start - 13 * day_ms; // day 7
        sqlx::query(
            "INSERT INTO usage_logs (id, request_id, user_id, virtual_key_mask, model, status_code, error_code, cost_nano_usd, duration_ms, created_at_ms)
             VALUES ('b_before', 'rb0', 'u2', 'sk-pilot-2222...2222', 'gpt-4o-mini', 200, NULL, 9999, 10, ?),
                    ('b_day0_start', 'rb1', 'u2', 'sk-pilot-2222...2222', 'gpt-4o-mini', 200, NULL, 100, 10, ?),
                    ('b_day0_end', 'rb2', 'u2', 'sk-pilot-2222...2222', 'gpt-4o-mini', 200, 'UPSTREAM_STREAM_INTERRUPTED', 200, 10, ?),
                    ('b_today_disc', 'rb3', 'u2', 'sk-pilot-2222...2222', 'gpt-4o-mini', 200, 'CLIENT_DISCONNECTED', 300, 10, ?),
                    ('b_today_502', 'rb4', 'u2', 'sk-pilot-2222...2222', 'gpt-4o-mini', 502, 'UPSTREAM_ERROR', 0, 10, ?),
                    ('b_future', 'rb5', 'u2', 'sk-pilot-2222...2222', 'gpt-4o-mini', 200, NULL, 8888, 10, ?)",
        )
        .bind(first_bucket - 1)
        .bind(first_bucket)
        .bind(first_bucket + day_ms - 1)
        .bind(today_start + 1_000)
        .bind(today_start + 2_000)
        .bind(today_start + day_ms)
        .execute(&db.writer)
        .await
        .unwrap();

        let agg = summarize_user_24h_and_14d_buckets(&db.reader, "u2", today_start + 10_000)
            .await
            .unwrap();
        assert_eq!(agg.buckets.len(), 14);
        assert_eq!(agg.buckets[0].spend_nano_usd, 300);
        assert_eq!(agg.buckets[0].requests, 2);
        assert_eq!(agg.buckets[0].failed_requests, 1);
        assert_eq!(agg.buckets[13].spend_nano_usd, 300);
        assert_eq!(agg.buckets[13].requests, 2);
        assert_eq!(agg.buckets[13].failed_requests, 1); // 502 counted, CLIENT_DISCONNECTED excluded

        db.shutdown().await.unwrap();
    }
}
