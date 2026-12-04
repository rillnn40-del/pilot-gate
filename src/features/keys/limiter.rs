use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use governor::clock::{Clock, DefaultClock};
use governor::state::{InMemoryState, NotKeyed};
use governor::{Quota, RateLimiter};

use crate::shared::error::{ApiError, OpenAiError};

const MAX_TRACKED_KEY_BUCKETS: usize = 10_000;

type DirectGcraLimiter = RateLimiter<NotKeyed, InMemoryState, DefaultClock>;

struct KeyBucket {
    rpm_limit: u32,
    limiter: Arc<DirectGcraLimiter>,
    last_seen: Instant,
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

        let now = Instant::now();
        let limiter = {
            let mut guard = self
                .buckets
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(existing) = guard.get_mut(key_id)
                && existing.rpm_limit == capped_rpm
            {
                existing.last_seen = now;
                Arc::clone(&existing.limiter)
            } else {
                if !guard.contains_key(key_id)
                    && guard.len() >= MAX_TRACKED_KEY_BUCKETS
                    && let Some(oldest_key) = guard
                        .iter()
                        .min_by_key(|(_, bucket)| bucket.last_seen)
                        .map(|(k, _)| k.clone())
                {
                    guard.remove(&oldest_key);
                }
                let fresh = Arc::new(RateLimiter::direct(Quota::per_minute(nz_rpm)));
                guard.insert(
                    key_id.to_string(),
                    KeyBucket {
                        rpm_limit: capped_rpm,
                        limiter: Arc::clone(&fresh),
                        last_seen: now,
                    },
                );
                fresh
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

    #[cfg(test)]
    fn tracked_bucket_count(&self) -> usize {
        self.buckets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .len()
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

    #[test]
    fn key_rate_limiter_caps_buckets_at_10k_and_evicts_least_recently_seen_zombie_keys() {
        let limiter = KeyRateLimiter::new();

        // 1. Seed oldest zombie key (rpm = 1 -> consumed once)
        assert!(limiter.check("vk_zombie_oldest", 1).is_ok());
        std::thread::sleep(Duration::from_millis(5));

        // 2. Seed an active key (rpm = 1) and fill up to 10,000 total buckets
        assert!(limiter.check("vk_hot_active", 1).is_ok());
        std::thread::sleep(Duration::from_millis(5));
        for idx in 0..9_998 {
            assert!(limiter.check(&format!("vk_fill_{idx}"), 60).is_ok());
        }
        assert_eq!(limiter.tracked_bucket_count(), 10_000);

        // 3. Touch `vk_hot_active` again (rate-limited hit still refreshes `last_seen`)
        std::thread::sleep(Duration::from_millis(5));
        assert!(limiter.check("vk_hot_active", 1).is_err());

        // 4. Insert 10 brand-new keys beyond the 10,000 cap
        std::thread::sleep(Duration::from_millis(5));
        for idx in 0..10 {
            assert!(limiter.check(&format!("vk_overflow_{idx}"), 60).is_ok());
        }

        // Cap must hold strictly at 10,000, oldest zombie evicted, hot active key retained
        assert_eq!(limiter.tracked_bucket_count(), 10_000);
        assert!(
            limiter.check("vk_hot_active", 1).is_err(),
            "recently seen active key must remain rate-limited and not be evicted"
        );
        let has_zombie = limiter
            .buckets
            .lock()
            .unwrap()
            .contains_key("vk_zombie_oldest");
        assert!(!has_zombie, "oldest zombie key bucket must be evicted");
    }

    #[test]
    fn inflight_limiter_enforces_concurrency_cap_soft_watermarks_and_raii_cleanup() {
        let limiter = UserInFlightLimiter::new();

        // 1. Single non-concurrent request with tiny positive balance (500 nano-USD) is allowed (ADR-02)
        let p0 = limiter
            .try_acquire("u1", "k1", 500, None, 0, 16, 10_000_000, 900)
            .expect("single request with 500 nano-USD must pass");
        assert_eq!(limiter.active_for_user("u1"), 1);
        assert_eq!(limiter.active_for_key("k1"), 1);
        drop(p0);
        assert_eq!(limiter.tracked_entries(), (0, 0));

        // 2. Malicious tenant with 100_000 nano-USD ($0.0001) firing 30 concurrent streams:
        //    #1 allowed (u_active=0 -> floor=0), #2..30 rejected (100_000 <= 1 * 10_000_000)
        let p_first = limiter
            .try_acquire("u_mal", "k_mal", 100_000, None, 0, 16, 10_000_000, 1_000)
            .expect("first stream allowed");
        for _ in 1..30 {
            let rej = limiter
                .try_acquire("u_mal", "k_mal", 100_000, None, 0, 16, 10_000_000, 1_000)
                .unwrap_err();
            assert_eq!(rej, InFlightRejection::InsufficientWalletBalance);
        }
        drop(p_first);
        assert_eq!(limiter.tracked_entries(), (0, 0));

        // 3. Sub-key soft watermark: wallet is rich ($100), key limit is $0.005 (5_000_000 nano-USD)
        let pk1 = limiter
            .try_acquire(
                "u_rich",
                "k_capped",
                100_000_000_000,
                Some(5_000_000),
                0,
                16,
                10_000_000,
                1_000,
            )
            .expect("first key stream allowed");
        let rej_key = limiter
            .try_acquire(
                "u_rich",
                "k_capped",
                100_000_000_000,
                Some(5_000_000),
                0,
                16,
                10_000_000,
                1_000,
            )
            .unwrap_err();
        assert_eq!(rej_key, InFlightRejection::InsufficientVirtualKeyQuota);
        drop(pk1);

        // 4. Hard user concurrency cap (`max_user_inflight = 2`)
        let c1 = limiter
            .try_acquire("u_cap", "k_a", 100_000_000_000, None, 0, 2, 10_000_000, 0)
            .unwrap();
        let c2 = limiter
            .try_acquire("u_cap", "k_b", 100_000_000_000, None, 0, 2, 10_000_000, 0)
            .unwrap();
        let cap_rej = limiter
            .try_acquire("u_cap", "k_b", 100_000_000_000, None, 0, 2, 10_000_000, 0)
            .unwrap_err();
        assert_eq!(cap_rej, InFlightRejection::TooManyConcurrentRequests);
        drop((c1, c2));
        assert_eq!(limiter.tracked_entries(), (0, 0));
    }

    #[test]
    fn inflight_limiter_blocks_single_large_payload_freeloading_and_concurrent_input_overdraft() {
        let limiter = UserInFlightLimiter::new();

        // 1. 1 nano-USD or 500 nano-USD balance sending $0.05 (50_000_000 nano-USD) estimated input -> rejected on #1!
        for tiny_bal in [1_i64, 500_i64] {
            let rej = limiter
                .try_acquire(
                    "u_freeloader",
                    "k_free",
                    tiny_bal,
                    None,
                    0,
                    16,
                    10_000_000,
                    50_000_000,
                )
                .unwrap_err();
            assert_eq!(rej, InFlightRejection::InsufficientWalletBalance);
        }

        // 2. $1.00 balance firing 2 concurrent $0.80 estimated input requests -> #1 allowed, #2 rejected ($1.001 < $1.60)!
        let hold_1 = limiter
            .try_acquire(
                "u_burst",
                "k_burst",
                1_000_000_000,
                None,
                0,
                16,
                10_000_000,
                800_000_000,
            )
            .expect("first $0.80 request must pass with $1.00 balance");
        let burst_rej = limiter
            .try_acquire(
                "u_burst",
                "k_burst",
                1_000_000_000,
                None,
                0,
                16,
                10_000_000,
                800_000_000,
            )
            .unwrap_err();
        assert_eq!(burst_rej, InFlightRejection::InsufficientWalletBalance);

        // Dropping hold_1 releases the $0.80 reservation cleanly
        drop(hold_1);
        assert_eq!(limiter.tracked_entries(), (0, 0));
        let hold_after_drop = limiter
            .try_acquire(
                "u_burst",
                "k_burst",
                1_000_000_000,
                None,
                0,
                16,
                10_000_000,
                800_000_000,
            )
            .expect("request after drop must pass");
        drop(hold_after_drop);
        assert_eq!(limiter.tracked_entries(), (0, 0));

        // 3. Sub-key quota $1.00 with rich wallet ($100) firing 2 concurrent $0.80 requests -> #2 rejected!
        let key_hold_1 = limiter
            .try_acquire(
                "u_rich_2",
                "k_one_dollar",
                100_000_000_000,
                Some(1_000_000_000),
                0,
                16,
                10_000_000,
                800_000_000,
            )
            .expect("first $0.80 key request must pass");
        let key_rej = limiter
            .try_acquire(
                "u_rich_2",
                "k_one_dollar",
                100_000_000_000,
                Some(1_000_000_000),
                0,
                16,
                10_000_000,
                800_000_000,
            )
            .unwrap_err();
        assert_eq!(key_rej, InFlightRejection::InsufficientVirtualKeyQuota);
        drop(key_hold_1);

        // 4. Zero reserve disables $0.001 tail grace strictly
        let strict_rej = limiter
            .try_acquire("u_strict", "k_strict", 500, None, 0, 16, 0, 900)
            .unwrap_err();
        assert_eq!(strict_rej, InFlightRejection::InsufficientWalletBalance);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InFlightRejection {
    TooManyConcurrentRequests,
    InsufficientWalletBalance,
    InsufficientVirtualKeyQuota,
}

impl InFlightRejection {
    pub fn into_openai_error(self) -> OpenAiError {
        match self {
            Self::TooManyConcurrentRequests => OpenAiError::rate_limited(
                "Too many concurrent in-flight requests for this account",
                1,
            ),
            Self::InsufficientWalletBalance => OpenAiError::insufficient_quota(
                "Insufficient wallet balance to cover concurrent in-flight requests",
            ),
            Self::InsufficientVirtualKeyQuota => OpenAiError::insufficient_quota(
                "Virtual key quota insufficient to cover concurrent in-flight requests",
            ),
        }
    }
}

const TAIL_PENETRATION_GRACE_NANO_USD: i128 = 1_000_000;

#[derive(Debug, Default, Clone, Copy)]
struct InFlightSlot {
    count: usize,
    reserved_nano_usd: i128,
}

#[derive(Debug, Default)]
struct InFlightTable {
    by_user: HashMap<String, InFlightSlot>,
    by_key: HashMap<String, InFlightSlot>,
}

#[derive(Clone, Default)]
pub struct UserInFlightLimiter {
    inner: Arc<Mutex<InFlightTable>>,
}

impl fmt::Debug for UserInFlightLimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (users, keys) = self.tracked_entries();
        f.debug_struct("UserInFlightLimiter")
            .field("active_users", &users)
            .field("active_keys", &keys)
            .finish()
    }
}

#[derive(Debug)]
pub struct InFlightPermit {
    table: Arc<Mutex<InFlightTable>>,
    user_id: String,
    key_id: String,
    hold_nano_usd: i128,
}

impl Drop for InFlightPermit {
    fn drop(&mut self) {
        let mut guard = self
            .table
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(slot) = guard.by_user.get_mut(&self.user_id) {
            slot.count = slot.count.saturating_sub(1);
            slot.reserved_nano_usd = (slot.reserved_nano_usd - self.hold_nano_usd).max(0);
            if slot.count == 0 {
                guard.by_user.remove(&self.user_id);
            }
        }
        if let Some(slot) = guard.by_key.get_mut(&self.key_id) {
            slot.count = slot.count.saturating_sub(1);
            slot.reserved_nano_usd = (slot.reserved_nano_usd - self.hold_nano_usd).max(0);
            if slot.count == 0 {
                guard.by_key.remove(&self.key_id);
            }
        }
    }
}

impl UserInFlightLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn try_acquire(
        &self,
        user_id: &str,
        key_id: &str,
        balance_nano_usd: i64,
        key_quota_limit_nano_usd: Option<i64>,
        key_quota_used_nano_usd: i64,
        max_user_inflight: usize,
        reserve_nano_usd: i64,
        estimated_input_cost_nano_usd: i64,
    ) -> Result<InFlightPermit, InFlightRejection> {
        let mut guard = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let u_slot = guard.by_user.get(user_id).copied().unwrap_or_default();
        if u_slot.count >= max_user_inflight {
            return Err(InFlightRejection::TooManyConcurrentRequests);
        }

        let reserve = i128::from(reserve_nano_usd.max(0));
        let est = i128::from(estimated_input_cost_nano_usd.max(0));
        let grace = if reserve > 0 {
            TAIL_PENETRATION_GRACE_NANO_USD
        } else {
            0
        };

        let wallet_bal = i128::from(balance_nano_usd);
        if wallet_bal <= u_slot.reserved_nano_usd {
            return Err(InFlightRejection::InsufficientWalletBalance);
        }
        if est > 0
            && wallet_bal.saturating_add(grace) < u_slot.reserved_nano_usd.saturating_add(est)
        {
            return Err(InFlightRejection::InsufficientWalletBalance);
        }

        let k_slot = guard.by_key.get(key_id).copied().unwrap_or_default();
        if let Some(limit) = key_quota_limit_nano_usd {
            let remaining = i128::from(limit) - i128::from(key_quota_used_nano_usd);
            if remaining <= k_slot.reserved_nano_usd {
                return Err(InFlightRejection::InsufficientVirtualKeyQuota);
            }
            if est > 0
                && remaining.saturating_add(grace) < k_slot.reserved_nano_usd.saturating_add(est)
            {
                return Err(InFlightRejection::InsufficientVirtualKeyQuota);
            }
        }

        let hold = reserve.max(est);
        let u_entry = guard.by_user.entry(user_id.to_string()).or_default();
        u_entry.count += 1;
        u_entry.reserved_nano_usd = u_entry.reserved_nano_usd.saturating_add(hold);

        let k_entry = guard.by_key.entry(key_id.to_string()).or_default();
        k_entry.count += 1;
        k_entry.reserved_nano_usd = k_entry.reserved_nano_usd.saturating_add(hold);

        Ok(InFlightPermit {
            table: Arc::clone(&self.inner),
            user_id: user_id.to_string(),
            key_id: key_id.to_string(),
            hold_nano_usd: hold,
        })
    }

    pub fn active_for_user(&self, user_id: &str) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .by_user
            .get(user_id)
            .map_or(0, |s| s.count)
    }

    pub fn active_for_key(&self, key_id: &str) -> usize {
        self.inner
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .by_key
            .get(key_id)
            .map_or(0, |s| s.count)
    }

    pub fn tracked_entries(&self) -> (usize, usize) {
        let guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        (guard.by_user.len(), guard.by_key.len())
    }
}
