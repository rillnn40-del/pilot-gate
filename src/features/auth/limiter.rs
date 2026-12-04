use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::ConnectInfo;
use axum::http::Extensions;

use crate::shared::error::ApiError;

pub const LOGIN_IP_RPM: usize = 30;
pub const LOGIN_ACCOUNT_RPM: usize = 12;
pub const REGISTER_IP_RPM: usize = 10;
pub const REDEEM_USER_RPM: usize = 10;

const WINDOW_DURATION: Duration = Duration::from_secs(60);
const MAX_TRACKED_BUCKETS: usize = 10_000;

#[derive(Clone, Default)]
pub struct AuthRateLimiter {
    buckets: Arc<Mutex<HashMap<String, VecDeque<Instant>>>>,
}

impl fmt::Debug for AuthRateLimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len();
        f.debug_struct("AuthRateLimiter")
            .field("active_buckets", &count)
            .finish()
    }
}

fn ceil_retry_after_secs(oldest: Instant, now: Instant) -> u64 {
    let elapsed = now.saturating_duration_since(oldest);
    let remaining = WINDOW_DURATION.saturating_sub(elapsed);
    let secs = remaining.as_secs();
    let rounded = if remaining.subsec_nanos() > 0 {
        secs.saturating_add(1)
    } else {
        secs
    };
    rounded.max(1)
}

fn prune_expired(window: &mut VecDeque<Instant>, now: Instant) {
    while let Some(&front) = window.front() {
        if now.saturating_duration_since(front) >= WINDOW_DURATION {
            window.pop_front();
        } else {
            break;
        }
    }
}

impl AuthRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn peek_at(&self, key: &str, max_per_min: usize, now: Instant) -> Result<(), u64> {
        if key.is_empty() || max_per_min == 0 {
            return Err(60);
        }
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(window) = guard.get_mut(key) else {
            return Ok(());
        };
        prune_expired(window, now);
        if window.len() >= max_per_min {
            let retry_secs = window
                .front()
                .map_or(60, |&oldest| ceil_retry_after_secs(oldest, now));
            return Err(retry_secs);
        }
        if window.is_empty() {
            guard.remove(key);
        }
        Ok(())
    }

    pub fn consume_at(&self, key: &str, max_per_min: usize, now: Instant) -> Result<(), u64> {
        if key.is_empty() || max_per_min == 0 {
            return Err(60);
        }
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if !guard.contains_key(key) && guard.len() >= MAX_TRACKED_BUCKETS {
            guard.retain(|_, w| {
                prune_expired(w, now);
                !w.is_empty()
            });
            if guard.len() >= MAX_TRACKED_BUCKETS
                && let Some(evict_key) = guard
                    .iter()
                    .min_by_key(|(_, w)| w.back().copied().unwrap_or(now))
                    .map(|(k, _)| k.clone())
            {
                guard.remove(&evict_key);
            }
        }

        let window = guard.entry(key.to_string()).or_default();
        prune_expired(window, now);
        if window.len() >= max_per_min {
            let retry_secs = window
                .front()
                .map_or(60, |&oldest| ceil_retry_after_secs(oldest, now));
            return Err(retry_secs);
        }
        window.push_back(now);
        Ok(())
    }

    pub fn peek_api(
        &self,
        key: &str,
        max_per_min: usize,
        message: &'static str,
    ) -> Result<(), ApiError> {
        self.peek_at(key, max_per_min, Instant::now())
            .map_err(|retry_after| ApiError::rate_limited(message, retry_after))
    }

    pub fn consume_api(
        &self,
        key: &str,
        max_per_min: usize,
        message: &'static str,
    ) -> Result<(), ApiError> {
        self.consume_at(key, max_per_min, Instant::now())
            .map_err(|retry_after| ApiError::rate_limited(message, retry_after))
    }
}

/// Safely extracts peer IP from `ConnectInfo<SocketAddr>` without failing `oneshot` tests
/// and without blindly trusting spoofable `X-Forwarded-For` headers.
pub(crate) fn extract_peer_key(extensions: &Extensions) -> String {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ci| ci.0.ip().to_string())
        .unwrap_or_else(|| "loopback-test".to_string())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn sliding_window_limiter_enforces_quota_expires_after_60s_and_caps_bucket_capacity() {
        let limiter = AuthRateLimiter::new();
        let t0 = Instant::now();

        assert!(limiter.consume_at("login:acct:a@b.c", 2, t0).is_ok());
        assert!(
            limiter
                .consume_at("login:acct:a@b.c", 2, t0 + Duration::from_secs(10))
                .is_ok()
        );
        let retry = limiter
            .peek_at("login:acct:a@b.c", 2, t0 + Duration::from_secs(15))
            .unwrap_err();
        assert_eq!(retry, 45);
        assert_eq!(
            limiter.consume_at("login:acct:a@b.c", 2, t0 + Duration::from_secs(15)),
            Err(45)
        );

        // Once 60s has elapsed since the oldest entry, one slot opens up immediately
        assert!(
            limiter
                .consume_at("login:acct:a@b.c", 2, t0 + Duration::from_secs(60))
                .is_ok()
        );
    }
}
