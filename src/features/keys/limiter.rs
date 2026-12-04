use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use governor::clock::{Clock, DefaultClock};
use governor::state::{InMemoryState, NotKeyed};
use governor::{Quota, RateLimiter};

use crate::shared::error::{ApiError, OpenAiError};

type DirectGcraLimiter = RateLimiter<NotKeyed, InMemoryState, DefaultClock>;

struct KeyBucket {
    rpm_limit: u32,
    limiter: Arc<DirectGcraLimiter>,
}

#[derive(Clone, Default)]
pub struct KeyRateLimiter {
    buckets: Arc<Mutex<HashMap<String, KeyBucket>>>,
}

impl fmt::Debug for KeyRateLimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let bucket_count = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len();
        f.debug_struct("KeyRateLimiter")
            .field("active_buckets", &bucket_count)
            .finish()
    }
}

fn ceil_duration_secs_min_one(dur: Duration) -> u64 {
    let secs = dur.as_secs();
    let rounded = if dur.subsec_nanos() > 0 {
        secs.saturating_add(1)
    } else {
        secs
    };
    rounded.max(1)
}

impl KeyRateLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Checks whether one request for `(key_id, rpm_limit)` is permitted by GCRA.
    /// Automatically rebuilds the per-key bucket if `rpm_limit` changed.
    /// Returns `Err(retry_after_secs)` with `retry_after_secs >= 1` when rate limited.
    pub fn check(&self, key_id: &str, rpm_limit: u32) -> Result<(), u64> {
        if key_id.is_empty() {
            return Err(60);
        }
        let capped_rpm = rpm_limit.min(10_000);
        let Some(nz_rpm) = NonZeroU32::new(capped_rpm) else {
            return Err(60);
        };

        let limiter = {
            let mut guard = self
                .buckets
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match guard.get(key_id) {
                Some(existing) if existing.rpm_limit == capped_rpm => Arc::clone(&existing.limiter),
                _ => {
                    let fresh = Arc::new(RateLimiter::direct(Quota::per_minute(nz_rpm)));
                    guard.insert(
                        key_id.to_string(),
                        KeyBucket {
                            rpm_limit: capped_rpm,
                            limiter: Arc::clone(&fresh),
                        },
                    );
                    fresh
                }
            }
        };

        match limiter.check() {
            Ok(()) => Ok(()),
            Err(not_until) => {
                let wait = not_until.wait_time_from(DefaultClock::default().now());
                Err(ceil_duration_secs_min_one(wait))
            }
        }
    }

    /// Evicts any cached GCRA state for `key_id` (used when RPM changes or key is disabled/revoked).
    pub fn invalidate(&self, key_id: &str) {
        let mut guard = self
            .buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.remove(key_id);
    }

    /// Data-plane (`/v1/*`) convenience wrapper returning OpenAI-compatible `429` + `Retry-After`.
    pub fn check_openai(&self, key_id: &str, rpm_limit: u32) -> Result<(), OpenAiError> {
        self.check(key_id, rpm_limit).map_err(|retry_after_secs| {
            OpenAiError::rate_limited(
                format!("Virtual key rate limit ({rpm_limit} RPM) exceeded"),
                retry_after_secs,
            )
        })
    }

    /// Control-plane (`/api/playground/*`) convenience wrapper returning `ApiError` `429` + `Retry-After`.
    pub fn check_api(&self, key_id: &str, rpm_limit: u32) -> Result<(), ApiError> {
        self.check(key_id, rpm_limit).map_err(|retry_after_secs| {
            ApiError::rate_limited(
                format!("Virtual key rate limit ({rpm_limit} RPM) exceeded"),
                retry_after_secs,
            )
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn enforces_per_key_gcra_rpm_and_rebuilds_bucket_immediately_on_rpm_increase() {
        let limiter = KeyRateLimiter::new();

        // Fail-closed on 0 RPM or empty key_id
        assert_eq!(limiter.check("", 60), Err(60));
        assert_eq!(limiter.check("vk_zero", 0), Err(60));

        // Key A with rpm = 2 allows 2 requests, rejects 3rd with retry_after_secs >= 1 (around 30s)
        assert!(limiter.check("vk_a", 2).is_ok());
        assert!(limiter.check("vk_a", 2).is_ok());
        let retry_secs = limiter.check("vk_a", 2).unwrap_err();
        assert!(
            retry_secs >= 1,
            "expected retry_after >= 1, got {retry_secs}"
        );
        assert!(
            retry_secs <= 30,
            "expected retry_after <= 30, got {retry_secs}"
        );

        // Key B is completely isolated from Key A
        assert!(limiter.check("vk_b", 1).is_ok());
        let retry_b = limiter.check("vk_b", 1).unwrap_err();
        assert!(retry_b >= 1);

        // Dynamically increasing Key A's RPM from 2 -> 10 immediately rebuilds its bucket
        for _ in 0..10 {
            assert!(
                limiter.check("vk_a", 10).is_ok(),
                "new 10 RPM bucket must immediately permit fresh burst"
            );
        }
        assert!(limiter.check("vk_a", 10).is_err());

        // Explicit invalidate clears bucket state as well
        limiter.invalidate("vk_b");
        assert!(limiter.check("vk_b", 1).is_ok());
    }

    #[test]
    fn ceiling_duration_rounds_subsecond_waits_up_and_floors_at_one_second() {
        assert_eq!(ceil_duration_secs_min_one(Duration::ZERO), 1);
        assert_eq!(ceil_duration_secs_min_one(Duration::from_nanos(1)), 1);
        assert_eq!(ceil_duration_secs_min_one(Duration::from_secs(1)), 1);
        assert_eq!(ceil_duration_secs_min_one(Duration::from_millis(1001)), 2);
    }
}
