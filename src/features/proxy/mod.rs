//! Multi-protocol LLM data plane (`/v1/models`, `/v1/chat/completions`, `/v1/responses`,
//! `/v1/embeddings`, `/v1/messages`, `/v1/messages/count_tokens`), pre-TTFT failover,
//! and `--dev` in-process `mock://` upstream simulator.
//!
//! Table ownership: `proxy` owns ZERO SQLite tables; all reads and `BEGIN IMMEDIATE` settlement
//! writes go exclusively through narrow `pub(crate)` functions on `auth`, `keys`, `channels`,
//! `billing`, and `observability`.

mod domain;
mod http;
mod mock_upstream;
mod settlement;
mod upstream;

use axum::Router;
use axum::routing::{get, post};

use crate::app::AppState;

pub(crate) use http::{
    PlaygroundMessage, PlaygroundRequestSpec, PlaygroundStreamEvent, execute_playground_completion,
};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/models", get(http::list_models_handler))
        .route(
            "/chat/completions",
            post(http::chat_completions_handler).layer(axum::extract::DefaultBodyLimit::max(
                domain::MAX_CHAT_REQUEST_BYTES + 1,
            )),
        )
        .route(
            "/responses",
            post(http::responses_handler).layer(axum::extract::DefaultBodyLimit::max(
                domain::MAX_CHAT_REQUEST_BYTES + 1,
            )),
        )
        .route(
            "/embeddings",
            post(http::embeddings_handler).layer(axum::extract::DefaultBodyLimit::max(
                domain::MAX_CHAT_REQUEST_BYTES + 1,
            )),
        )
        .route(
            "/messages",
            post(http::anthropic_messages_handler).layer(axum::extract::DefaultBodyLimit::max(
                domain::MAX_CHAT_REQUEST_BYTES + 1,
            )),
        )
        .route(
            "/messages/count_tokens",
            post(http::anthropic_count_tokens_handler).layer(axum::extract::DefaultBodyLimit::max(
                domain::MAX_CHAT_REQUEST_BYTES + 1,
            )),
        )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use futures_util::StreamExt;

    use super::*;
    use crate::features::auth::ensure_bootstrap_accounts;
    use crate::features::channels::ensure_dev_channels_and_pricings;
    use crate::features::keys::AuthenticatedVirtualKey;
    use crate::shared::config::AppConfig;
    use crate::shared::crypto;
    use crate::shared::db::DbPools;
    use crate::shared::error::now_ms;

    async fn setup_playground_state() -> (AppState, AuthenticatedVirtualKey) {
        let cfg =
            AppConfig::parse_from(["pilot-gate", "--dev", "--database-url", "sqlite::memory:"])
                .unwrap();
        let db = DbPools::connect(&cfg.database_url).await.unwrap();
        db.run_migrations().await.unwrap();
        ensure_bootstrap_accounts(&cfg, &db).await.unwrap();
        ensure_dev_channels_and_pricings(&cfg, &db).await.unwrap();

        let now = now_ms();
        let user_id: String =
            sqlx::query_scalar("SELECT id FROM users WHERE email = 'demo@pilot.local'")
                .fetch_one(&db.reader)
                .await
                .unwrap();
        let raw_key = crypto::generate_virtual_key_plaintext();
        let key_hash = crypto::sha256_hex(&raw_key);
        let key_mask = crypto::mask_secret(&raw_key);
        sqlx::query(
            "INSERT INTO virtual_keys (id, user_id, name, key_hash, key_mask, enabled, rpm_limit, quota_limit_nano_usd, quota_used_nano_usd, allowed_models_json, created_at_ms, updated_at_ms)
             VALUES ('vk_pg_1', ?, 'Playground Key', ?, ?, 1, 2, NULL, 0, '[\"deepseek-v4-pro\"]', ?, ?)",
        )
        .bind(&user_id)
        .bind(&key_hash)
        .bind(&key_mask)
        .bind(now)
        .bind(now)
        .execute(&db.writer)
        .await
        .unwrap();

        let state = AppState::new(cfg, db).expect("build AppState");
        let vkey = crate::features::keys::authenticate_bearer_key(&state.db.reader, &raw_key, now)
            .await
            .unwrap();
        (state, vkey)
    }

    #[tokio::test]
    async fn playground_contract_emits_meta_reasoning_content_deltas_done_and_enforces_rpm_and_drop_settlement()
     {
        let (state, vkey) = setup_playground_state().await;
        let mut live_rx = state.live_hub.subscribe();
        let initial_balance: i64 =
            sqlx::query_scalar("SELECT balance_nano_usd FROM users WHERE id = ?")
                .bind(&vkey.user_id)
                .fetch_one(&state.db.reader)
                .await
                .unwrap();

        // 1. Streaming Playground completion with reasoning + content + atomic settlement
        let events: Vec<PlaygroundStreamEvent> = execute_playground_completion(
            state.clone(),
            vkey.clone(),
            PlaygroundRequestSpec {
                request_id: "req_pg_stream_1".to_string(),
                model: "deepseek-v4-pro".to_string(),
                messages: vec![PlaygroundMessage {
                    role: "user".to_string(),
                    content: "Explain quantum tunneling briefly.".to_string(),
                }],
                max_tokens: Some(128),
                temperature: Some(0.2),
                stream: true,
            },
        )
        .collect()
        .await;

        assert!(matches!(
            events.first(),
            Some(PlaygroundStreamEvent::Meta { request_id, model, .. })
            if request_id == "req_pg_stream_1" && model == "deepseek-v4-pro"
        ));
        assert!(events.iter().any(|ev| matches!(
            ev,
            PlaygroundStreamEvent::Delta {
                reasoning: Some(r),
                ..
            } if !r.is_empty()
        )));
        assert!(events.iter().any(|ev| matches!(
            ev,
            PlaygroundStreamEvent::Delta {
                content: Some(c),
                ..
            } if !c.is_empty()
        )));

        let Some(PlaygroundStreamEvent::Done {
            prompt_tokens,
            completion_tokens,
            is_estimated_usage,
            cost_nano_usd,
            balance_after_nano_usd,
            ..
        }) = events.last()
        else {
            panic!("expected final Done event, got {events:?}");
        };
        assert!(*prompt_tokens > 0);
        assert!(*completion_tokens > 0);
        assert!(!*is_estimated_usage);
        assert!(*cost_nano_usd > 0);
        assert_eq!(*balance_after_nano_usd, initial_balance - *cost_nano_usd);
        let live_ev = live_rx
            .try_recv()
            .expect("live_hub must receive completed event");
        assert_eq!(live_ev.event.request_id, "req_pg_stream_1");
        assert_eq!(live_ev.event.cost_nano_usd, *cost_nano_usd);

        // 2. Disallowed model yields Meta -> Error(403, MODEL_NOT_ALLOWED) without burning RPM
        let disallowed_events: Vec<PlaygroundStreamEvent> = execute_playground_completion(
            state.clone(),
            vkey.clone(),
            PlaygroundRequestSpec {
                request_id: "req_pg_forbidden".to_string(),
                model: "gpt-6.2-astra".to_string(),
                messages: vec![PlaygroundMessage {
                    role: "user".to_string(),
                    content: "Hi".to_string(),
                }],
                max_tokens: None,
                temperature: None,
                stream: true,
            },
        )
        .collect()
        .await;
        assert!(matches!(
            disallowed_events.last(),
            Some(PlaygroundStreamEvent::Error { status: 403, .. })
        ));

        // 3. Second allowed request uses the 2nd RPM slot; 3rd allowed request hits 429 RATE_LIMITED
        let _second_ok: Vec<PlaygroundStreamEvent> = execute_playground_completion(
            state.clone(),
            vkey.clone(),
            PlaygroundRequestSpec {
                request_id: "req_pg_2".to_string(),
                model: "deepseek-v4-pro".to_string(),
                messages: vec![PlaygroundMessage {
                    role: "user".to_string(),
                    content: "Second call".to_string(),
                }],
                max_tokens: None,
                temperature: None,
                stream: false,
            },
        )
        .collect()
        .await;

        let rate_limited: Vec<PlaygroundStreamEvent> = execute_playground_completion(
            state.clone(),
            vkey.clone(),
            PlaygroundRequestSpec {
                request_id: "req_pg_3".to_string(),
                model: "deepseek-v4-pro".to_string(),
                messages: vec![PlaygroundMessage {
                    role: "user".to_string(),
                    content: "Third call".to_string(),
                }],
                max_tokens: None,
                temperature: None,
                stream: true,
            },
        )
        .collect()
        .await;
        assert!(matches!(
            rate_limited.last(),
            Some(PlaygroundStreamEvent::Error {
                status: 429,
                code,
                retry_after_sec: Some(secs),
                ..
            }) if code == "RATE_LIMITED" && *secs >= 1
        ));

        // 4. Reset limiter and point channel to mock://slow-stream, then Drop mid-stream
        state.rate_limiter.invalidate(&vkey.id);
        sqlx::query(
            "UPDATE channels SET base_url = 'mock://slow-stream?chunk_delay_ms=80&chunks=25'",
        )
        .execute(&state.db.writer)
        .await
        .unwrap();

        let mut drop_stream = execute_playground_completion(
            state.clone(),
            vkey.clone(),
            PlaygroundRequestSpec {
                request_id: "req_pg_drop_abort".to_string(),
                model: "deepseek-v4-pro".to_string(),
                messages: vec![PlaygroundMessage {
                    role: "user".to_string(),
                    content: "Stream slowly then disconnect".to_string(),
                }],
                max_tokens: None,
                temperature: None,
                stream: true,
            },
        );
        let ev_meta = drop_stream.next().await.unwrap();
        assert!(matches!(ev_meta, PlaygroundStreamEvent::Meta { .. }));
        let ev_delta = drop_stream.next().await.unwrap();
        assert!(matches!(ev_delta, PlaygroundStreamEvent::Delta { .. }));
        drop(drop_stream);

        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
        let dropped_err_code: Option<String> = sqlx::query_scalar(
            "SELECT error_code FROM usage_logs WHERE request_id = 'req_pg_drop_abort'",
        )
        .fetch_one(&state.db.reader)
        .await
        .unwrap();
        assert_eq!(dropped_err_code.as_deref(), Some("CLIENT_DISCONNECTED"));

        state.db.shutdown().await.unwrap();
    }
}
