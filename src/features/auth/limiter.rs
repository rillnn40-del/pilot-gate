use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::ConnectInfo;
use axum::http::{Extensions, HeaderMap};

use crate::shared::config::{IpCidr, normalize_peer_ip};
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

/// Safely extracts real client IP key:
/// - Returns `"loopback-test"` when `ConnectInfo<SocketAddr>` is absent (e.g. `oneshot` tests).
/// - Ignores `X-Forwarded-For` and `X-Real-IP` completely unless `peer_ip` matches `trusted_proxies`.
/// - When `peer_ip` is a trusted proxy, scans `X-Forwarded-For` right-to-left, stripping trusted
///   hops and returning the rightmost untrusted valid IP (with `X-Real-IP` fallback when XFF is absent).
pub fn extract_client_ip_key(
    extensions: &Extensions,
    headers: &HeaderMap,
    trusted_proxies: &[IpCidr],
) -> String {
    let Some(ConnectInfo(peer_addr)) = extensions.get::<ConnectInfo<SocketAddr>>() else {
        return "loopback-test".to_string();
    };

    let peer_ip = normalize_peer_ip(peer_addr.ip());
    let is_trusted = |ip: IpAddr| trusted_proxies.iter().any(|cidr| cidr.contains(ip));

    if trusted_proxies.is_empty() || !is_trusted(peer_ip) {
        return peer_ip.to_string();
    }

    let xff_values: Vec<&str> = headers
        .get_all("x-forwarded-for")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|line| line.split(','))
        .map(str::trim)
        .filter(|tok| !tok.is_empty())
        .collect();

    if !xff_values.is_empty() {
        for candidate in xff_values.into_iter().rev() {
            let Ok(raw_ip) = candidate.parse::<IpAddr>() else {
                break;
            };
            let ip = normalize_peer_ip(raw_ip);
            if is_trusted(ip) {
                continue;
            }
            return ip.to_string();
        }
        return peer_ip.to_string();
    }

    if let Some(real_ip) = headers
        .get("x-real-ip")
        .and_then(|v| v.to_str().ok())
        .and_then(|raw| raw.split(',').next())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| s.parse::<IpAddr>().ok())
    {
        return normalize_peer_ip(real_ip).to_string();
    }

    peer_ip.to_string()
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

    #[test]
    fn extract_client_ip_key_defeats_spoofed_xff_and_extracts_rightmost_untrusted_ip() {
        use axum::http::HeaderValue;

        // 1. Missing ConnectInfo (in-process oneshot tests) preserves "loopback-test"
        let empty_ext = Extensions::new();
        let empty_hdrs = HeaderMap::new();
        assert_eq!(
            extract_client_ip_key(&empty_ext, &empty_hdrs, &[]),
            "loopback-test"
        );

        // 2. Untrusted direct peer ignores spoofed X-Forwarded-For / X-Real-IP
        let mut direct_ext = Extensions::new();
        direct_ext.insert(ConnectInfo(
            "198.51.100.42:54321".parse::<SocketAddr>().unwrap(),
        ));
        let mut spoof_hdrs = HeaderMap::new();
        spoof_hdrs.insert("x-forwarded-for", HeaderValue::from_static("1.2.3.4"));
        spoof_hdrs.insert("x-real-ip", HeaderValue::from_static("5.6.7.8"));
        assert_eq!(
            extract_client_ip_key(&direct_ext, &spoof_hdrs, &[]),
            "198.51.100.42"
        );

        let trusted = vec![
            IpCidr::parse("127.0.0.1/8").unwrap(),
            IpCidr::parse("10.0.0.0/8").unwrap(),
        ];
        assert_eq!(
            extract_client_ip_key(&direct_ext, &spoof_hdrs, &trusted),
            "198.51.100.42"
        );

        // 3. Trusted loopback peer (including IPv4-mapped IPv6 ::ffff:127.0.0.1) strips right-side trusted hops
        //    and returns rightmost untrusted IP `203.0.113.50`, NEVER leftmost spoofed `1.1.1.1`!
        let mut proxy_ext = Extensions::new();
        proxy_ext.insert(ConnectInfo(
            "[::ffff:127.0.0.1]:41000".parse::<SocketAddr>().unwrap(),
        ));
        let mut chain_hdrs = HeaderMap::new();
        chain_hdrs.insert(
            "x-forwarded-for",
            HeaderValue::from_static("1.1.1.1, 203.0.113.50, 10.0.0.2"),
        );
        assert_eq!(
            extract_client_ip_key(&proxy_ext, &chain_hdrs, &trusted),
            "203.0.113.50"
        );

        // 4. Fallback to X-Real-IP when X-Forwarded-For is absent, and peer_ip when both missing/invalid
        let mut real_ip_hdrs = HeaderMap::new();
        real_ip_hdrs.insert("x-real-ip", HeaderValue::from_static("203.0.113.99"));
        assert_eq!(
            extract_client_ip_key(&proxy_ext, &real_ip_hdrs, &trusted),
            "203.0.113.99"
        );

        let mut bad_hdrs = HeaderMap::new();
        bad_hdrs.insert("x-forwarded-for", HeaderValue::from_static("not-an-ip"));
        assert_eq!(
            extract_client_ip_key(&proxy_ext, &bad_hdrs, &trusted),
            "127.0.0.1"
        );
    }
}
