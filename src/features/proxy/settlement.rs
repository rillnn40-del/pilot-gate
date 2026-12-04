//! Out-of-transaction nano-USD calculation and `< 5ms` `BEGIN IMMEDIATE` atomic settlement.
//!
//! Hard Invariants #1, #2, #4:
//! - All monetary calculations run outside SQLite transactions using `i64`/`i128` ceiling math.
//! - Zero prompt or completion text is ever passed into `usage_logs` or `wallet_ledger`.
//! - Single writer lock (`BEGIN IMMEDIATE`) executes 5 narrow cross-slice SQL helpers and commits
//!   immediately, then broadcasts the redacted `RecordedLiveRequest` to `LiveTrafficHub`.

use std::sync::atomic::{AtomicU64, Ordering};

use rand::Rng as _;

use super::domain::ExactTokenUsage;
use crate::app::AppState;
use crate::features::observability::{LiveEventDto, NewUsageLog, RecordedLiveRequest};
use crate::features::{auth, billing, channels, keys, observability};
use crate::shared::error::{ApiError, now_ms};
use crate::shared::money::{compute_usage_cost_with_cache_nano_usd, estimate_tokens_from_bytes};

#[derive(Debug, Clone)]
pub(super) struct SettlementInput {
    pub request_id: String,
    pub user_id: String,
    pub virtual_key_id: String,
    pub virtual_key_mask: String,
    pub channel_id: String,
    pub channel_name: String,
    pub channel_key_id: String,
    pub logical_model: String,
    pub input_nano_per_1m: i64,
    pub cached_input_nano_per_1m: Option<i64>,
    pub output_nano_per_1m: i64,
    pub is_stream: bool,
    pub prompt_bytes: usize,
    pub emitted_completion_bytes: usize,
    pub exact_usage: Option<ExactTokenUsage>,
    pub partial_prompt_usage: Option<(u64, u64)>,
    pub ttft_ms: i64,
    pub duration_ms: i64,
    pub failover_attempts: i64,
    pub error_code: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SettlementOutcome {
    pub usage_log_id: String,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub completion_tokens: u64,
    pub is_estimated_usage: bool,
    pub cost_nano_usd: i64,
    pub balance_after_nano_usd: i64,
}

#[derive(Debug, Clone)]
pub(super) struct FailedProxyLogInput {
    pub request_id: String,
    pub user_id: String,
    pub virtual_key_id: String,
    pub virtual_key_mask: String,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
    pub logical_model: String,
    pub is_stream: bool,
    pub status_code: i64,
    pub error_code: String,
    pub duration_ms: i64,
    pub failover_attempts: i64,
}

static USAGE_LOG_ID_SEQ: AtomicU64 = AtomicU64::new(1);

fn generate_usage_log_id() -> String {
    let seq = USAGE_LOG_ID_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut bytes = [0_u8; 4];
    rand::rng().fill(&mut bytes);
    format!("ulg_{seq:016x}_{}", hex::encode(bytes))
}

pub(super) async fn settle_completed_request(
    state: &AppState,
    input: SettlementInput,
) -> Result<SettlementOutcome, ApiError> {
    let _settlement_guard = state.track_settlement();
    let (prompt_tokens, cached_tokens, completion_tokens, is_estimated_usage) =
        match (input.exact_usage, input.partial_prompt_usage) {
            (Some(u), _) => (
                u.prompt_tokens,
                u.cached_tokens.min(u.prompt_tokens),
                u.completion_tokens,
                false,
            ),
            (None, Some((pt, ct))) => (
                pt,
                ct.min(pt),
                estimate_tokens_from_bytes(input.emitted_completion_bytes),
                true,
            ),
            (None, None) => (
                estimate_tokens_from_bytes(input.prompt_bytes),
                0,
                estimate_tokens_from_bytes(input.emitted_completion_bytes),
                true,
            ),
        };

    let cost_nano_usd = compute_usage_cost_with_cache_nano_usd(
        prompt_tokens,
        cached_tokens,
        completion_tokens,
        input.input_nano_per_1m,
        input.cached_input_nano_per_1m,
        input.output_nano_per_1m,
    )
    .map_err(|err| {
        tracing::error!(error = %err, model = %input.logical_model, "usage cost calculation failed");
        ApiError::internal("failed to compute usage charge")
    })?;

    let prompt_tokens_i64 = i64::try_from(prompt_tokens).unwrap_or(i64::MAX);
    let cached_tokens_i64 = i64::try_from(cached_tokens).unwrap_or(i64::MAX);
    let completion_tokens_i64 = i64::try_from(completion_tokens).unwrap_or(i64::MAX);
    let ttft_clamped = input.ttft_ms.max(0);
    let duration_clamped = input.duration_ms.max(ttft_clamped);

    let delta_nano_usd = cost_nano_usd.saturating_neg();

    let mut tx = state.db.begin_immediate().await?;
    let usage_log_id = generate_usage_log_id();
    let settled_at_ms = now_ms();
    let updated_user =
        auth::apply_balance_delta_in_tx(&mut tx, &input.user_id, delta_nano_usd, settled_at_ms)
            .await?;
    let key_existed =
        keys::record_key_spend_in_tx(&mut tx, &input.virtual_key_id, cost_nano_usd, settled_at_ms)
            .await?;
    billing::append_usage_charge_in_tx(
        &mut tx,
        &input.user_id,
        cost_nano_usd,
        updated_user.balance_nano_usd,
        &usage_log_id,
        &input.logical_model,
        settled_at_ms,
    )
    .await?;
    match input.error_code.as_deref() {
        None => {
            channels::record_upstream_key_success_in_tx(
                &mut tx,
                &input.channel_key_id,
                settled_at_ms,
            )
            .await?;
        }
        Some(code @ ("UPSTREAM_STREAM_INTERRUPTED" | "UPSTREAM_STREAM_TIMEOUT")) => {
            let _ = channels::record_upstream_key_failure_in_tx(
                &mut tx,
                &input.channel_key_id,
                None,
                None,
                code,
                settled_at_ms,
            )
            .await?;
        }
        Some(_) => {
            // Client disconnect: neither penalize nor clear upstream key cooldown
        }
    }

    let is_live_error = observability::is_usage_error(200, input.error_code.as_deref());
    let log_entry = NewUsageLog {
        id: usage_log_id.clone(),
        request_id: input.request_id.clone(),
        user_id: input.user_id.clone(),
        virtual_key_id: key_existed.then_some(input.virtual_key_id.clone()),
        virtual_key_mask: input.virtual_key_mask.clone(),
        channel_id: Some(input.channel_id.clone()),
        channel_name: Some(input.channel_name.clone()),
        model: input.logical_model.clone(),
        is_stream: input.is_stream,
        status_code: 200,
        error_code: input.error_code,
        prompt_tokens: prompt_tokens_i64,
        cached_tokens: cached_tokens_i64,
        completion_tokens: completion_tokens_i64,
        is_estimated_usage,
        cost_nano_usd,
        ttft_ms: Some(ttft_clamped),
        duration_ms: duration_clamped,
        failover_attempts: input.failover_attempts.max(0),
        created_at_ms: settled_at_ms,
    };
    observability::insert_usage_log_in_tx(&mut tx, &log_entry).await?;
    tx.commit().await?;

    state.live_hub.publish_completed(RecordedLiveRequest {
        event: LiveEventDto {
            id: usage_log_id.clone(),
            request_id: input.request_id,
            model: input.logical_model,
            virtual_key_mask: input.virtual_key_mask,
            channel_name: Some(input.channel_name),
            status_code: 200,
            duration_ms: duration_clamped,
            cost_nano_usd,
            created_at_ms: settled_at_ms,
        },
        total_tokens: prompt_tokens_i64.saturating_add(completion_tokens_i64),
        is_error: is_live_error,
    });

    Ok(SettlementOutcome {
        usage_log_id,
        prompt_tokens,
        cached_tokens,
        completion_tokens,
        is_estimated_usage,
        cost_nano_usd,
        balance_after_nano_usd: updated_user.balance_nano_usd,
    })
}

pub(super) async fn record_failed_proxy_attempt(
    state: &AppState,
    input: FailedProxyLogInput,
) -> Result<(), ApiError> {
    let duration_clamped = input.duration_ms.max(0);

    let mut tx = state.db.begin_immediate().await?;
    let usage_log_id = generate_usage_log_id();
    let created_at_ms = now_ms();
    let key_existed = keys::virtual_key_exists_in_tx(&mut tx, &input.virtual_key_id).await?;
    let log_entry = NewUsageLog {
        id: usage_log_id.clone(),
        request_id: input.request_id.clone(),
        user_id: input.user_id,
        virtual_key_id: key_existed.then_some(input.virtual_key_id),
        virtual_key_mask: input.virtual_key_mask.clone(),
        channel_id: input.channel_id,
        channel_name: input.channel_name.clone(),
        model: input.logical_model.clone(),
        is_stream: input.is_stream,
        status_code: input.status_code,
        error_code: Some(input.error_code),
        prompt_tokens: 0,
        cached_tokens: 0,
        completion_tokens: 0,
        is_estimated_usage: false,
        cost_nano_usd: 0,
        ttft_ms: None,
        duration_ms: duration_clamped,
        failover_attempts: input.failover_attempts.max(0),
        created_at_ms,
    };
    observability::insert_usage_log_in_tx(&mut tx, &log_entry).await?;
    tx.commit().await?;

    state.live_hub.publish_completed(RecordedLiveRequest {
        event: LiveEventDto {
            id: usage_log_id,
            request_id: input.request_id,
            model: input.logical_model,
            virtual_key_mask: input.virtual_key_mask,
            channel_name: input.channel_name,
            status_code: input.status_code,
            duration_ms: duration_clamped,
            cost_nano_usd: 0,
            created_at_ms,
        },
        total_tokens: 0,
        is_error: true,
    });

    Ok(())
}
