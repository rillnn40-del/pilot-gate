//! Outbound upstream URL validation and private/loopback/metadata IP guard.
//!
//! Enforces Hard Invariant #5 (Fail-closed SSRF boundary):
//! - Permanently blocks cloud metadata (`169.254.169.254`, `169.254.0.0/16`, `fe80::/10`,
//!   `fd00:ec2::254`, `100.100.100.200`), unspecified (`0.0.0.0/8`, `::`), broadcast
//!   (`255.255.255.255`), multicast, and IPv4-mapped/translated IPv6 equivalents regardless
//!   of `allow_private`.
//! - Blocks loopback, `localhost`, RFC1918, CGNAT `100.64.0.0/10`, and IPv6 ULA `fc00::/7`
//!   unless `allow_private` (`--allow-private-upstream`) is explicitly enabled.
//! - Permits only `http://` and `https://` without URL credentials, plus `mock://` strictly
//!   when `allow_mock` (`--dev` / test mode) is enabled.

use std::fmt;
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use url::{Host, Url};

use crate::shared::error::ApiError;

const DNS_LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SsrfError {
    EmptyUrl,
    InvalidUrl(String),
    SchemeNotAllowed(String),
    CredentialsNotAllowed,
    QueryOrFragmentNotAllowed,
    MissingHost,
    BlockedMetadataOrSpecialIp(IpAddr),
    BlockedMetadataHostname(String),
    BlockedPrivateOrLoopbackIp(IpAddr),
    BlockedPrivateHostname(String),
    DnsResolutionFailed { host: String, reason: String },
    DnsReturnedNoAddresses { host: String },
}

impl fmt::Display for SsrfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyUrl => write!(f, "upstream base URL must not be empty"),
            Self::InvalidUrl(reason) => write!(f, "invalid upstream URL: {reason}"),
            Self::SchemeNotAllowed(scheme) => write!(
                f,
                "scheme '{scheme}://' is not allowed (only http:// and https:// are permitted; mock:// requires --dev)"
            ),
            Self::CredentialsNotAllowed => {
                write!(
                    f,
                    "embedded userinfo credentials in upstream URL are forbidden"
                )
            }
            Self::QueryOrFragmentNotAllowed => {
                write!(
                    f,
                    "query parameters and fragments are not allowed in http/https base URL"
                )
            }
            Self::MissingHost => write!(f, "upstream URL must include a valid host"),
            Self::BlockedMetadataOrSpecialIp(ip) => write!(
                f,
                "upstream IP '{ip}' is permanently blocked (link-local/cloud metadata, unspecified, broadcast, or multicast)"
            ),
            Self::BlockedMetadataHostname(host) => write!(
                f,
                "upstream host '{host}' is permanently blocked (cloud metadata endpoint)"
            ),
            Self::BlockedPrivateOrLoopbackIp(ip) => write!(
                f,
                "private or loopback upstream IP '{ip}' is blocked by default (pass --allow-private-upstream for trusted LAN endpoints)"
            ),
            Self::BlockedPrivateHostname(host) => write!(
                f,
                "private or loopback upstream host '{host}' is blocked by default (pass --allow-private-upstream for trusted LAN endpoints)"
            ),
            Self::DnsResolutionFailed { host, reason } => {
                write!(f, "failed to resolve upstream host '{host}': {reason}")
            }
            Self::DnsReturnedNoAddresses { host } => {
                write!(f, "upstream host '{host}' resolved to zero IP addresses")
            }
        }
    }
}

impl std::error::Error for SsrfError {}

impl From<SsrfError> for ApiError {
    fn from(err: SsrfError) -> Self {
        Self::ssrf_blocked(err.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedUpstreamUrl {
    pub normalized_url: String,
    pub host: String,
    pub port: Option<u16>,
    pub resolved_addrs: Vec<SocketAddr>,
}

pub type BoxResolveFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + 'a>>;

pub trait DnsResolver: Send + Sync {
    fn resolve<'a>(&'a self, host: &'a str, port: u16) -> BoxResolveFuture<'a>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct TokioDnsResolver;

impl DnsResolver for TokioDnsResolver {
    fn resolve<'a>(&'a self, host: &'a str, port: u16) -> BoxResolveFuture<'a> {
        Box::pin(async move {
            let fut = tokio::net::lookup_host((host, port));
            match tokio::time::timeout(DNS_LOOKUP_TIMEOUT, fut).await {
                Ok(Ok(addrs)) => Ok(addrs.collect()),
                Ok(Err(io_err)) => Err(io_err.to_string()),
                Err(_) => Err("DNS lookup timed out".to_string()),
            }
        })
    }
}

/// Pure IP address boundary check.
///
/// Permanently blocks cloud metadata (`169.254.0.0/16`, `fe80::/10`, `fd00:ec2::254`,
/// `100.100.100.200`), unspecified (`0.0.0.0/8`, `::`), broadcast (`255.255.255.255`),
/// Class E reserved (`240.0.0.0/4`), multicast, and IPv4-mapped/embedded IPv6 equivalents
/// even when `allow_private` is `true`.
pub fn validate_ip_addr(ip: IpAddr, allow_private: bool) -> Result<(), SsrfError> {
    match ip {
        IpAddr::V4(v4) => validate_ipv4(v4, ip, allow_private),
        IpAddr::V6(v6) => {
            if let Some(embedded_v4) = extract_embedded_ipv4(v6) {
                return validate_ipv4(embedded_v4, ip, allow_private);
            }
            validate_ipv6(v6, allow_private)
        }
    }
}

fn extract_embedded_ipv4(v6: Ipv6Addr) -> Option<Ipv4Addr> {
    if let Some(mapped) = v6.to_ipv4_mapped() {
        return Some(mapped);
    }

    let segs = v6.segments();
    // SIIT IPv4-translated `::ffff:0:a.b.c.d` (RFC 2765)
    if segs[0..6] == [0, 0, 0, 0, 0xffff, 0] {
        return Some(ipv4_from_u16_pair(segs[6], segs[7]));
    }
    // NAT64 well-known prefix `64:ff9b::/96` (RFC 6052)
    if segs[0] == 0x0064 && segs[1] == 0xff9b && segs[2..6] == [0, 0, 0, 0] {
        return Some(ipv4_from_u16_pair(segs[6], segs[7]));
    }
    // 6to4 prefix `2002::/16` (RFC 3056) embeds IPv4 in segments[1..=2]
    if segs[0] == 0x2002 {
        return Some(ipv4_from_u16_pair(segs[1], segs[2]));
    }
    // Deprecated IPv4-compatible `::a.b.c.d` (excluding `::` and `::1`)
    if segs[0..6] == [0, 0, 0, 0, 0, 0] && !v6.is_unspecified() && !v6.is_loopback() {
        return Some(ipv4_from_u16_pair(segs[6], segs[7]));
    }

    None
}

fn ipv4_from_u16_pair(hi: u16, lo: u16) -> Ipv4Addr {
    let [a, b] = hi.to_be_bytes();
    let [c, d] = lo.to_be_bytes();
    Ipv4Addr::new(a, b, c, d)
}

fn validate_ipv4(v4: Ipv4Addr, original: IpAddr, allow_private: bool) -> Result<(), SsrfError> {
    let octets = v4.octets();

    // 1. Permanent deadlock regardless of `allow_private`:
    // - 169.254.0.0/16 link-local & AWS/GCP/Azure IMDS (169.254.169.254)
    // - 100.100.100.200 Alibaba Cloud IMDS
    // - 0.0.0.0/8 unspecified ("this network")
    // - 224.0.0.0/4 multicast
    // - 240.0.0.0/4 reserved + 255.255.255.255 broadcast
    let is_link_local = octets[0] == 169 && octets[1] == 254;
    let is_aliyun_imds = octets == [100, 100, 100, 200];
    let is_this_network = octets[0] == 0;
    let is_reserved_or_broadcast = octets[0] >= 240 || v4.is_broadcast();

    if is_link_local
        || is_aliyun_imds
        || is_this_network
        || v4.is_multicast()
        || is_reserved_or_broadcast
    {
        return Err(SsrfError::BlockedMetadataOrSpecialIp(original));
    }

    // 2. Private / Loopback / CGNAT ranges (blocked unless `--allow-private-upstream`)
    if !allow_private {
        let is_cgnat = octets[0] == 100 && (octets[1] & 0b1100_0000) == 64;
        if v4.is_loopback() || v4.is_private() || is_cgnat {
            return Err(SsrfError::BlockedPrivateOrLoopbackIp(original));
        }
    }

    Ok(())
}

fn validate_ipv6(v6: Ipv6Addr, allow_private: bool) -> Result<(), SsrfError> {
    let original = IpAddr::V6(v6);
    let segs = v6.segments();

    // 1. Permanent deadlock regardless of `allow_private`:
    // - `::` unspecified
    // - `ff00::/8` multicast
    // - `fe80::/10` link-local unicast
    // - `fd00:ec2::254` AWS EC2 IPv6 IMDS
    let is_link_local = (segs[0] & 0xffc0) == 0xfe80;
    let is_aws_ipv6_imds = segs == [0xfd00, 0x0ec2, 0, 0, 0, 0, 0, 0x0254];
    if v6.is_unspecified() || v6.is_multicast() || is_link_local || is_aws_ipv6_imds {
        return Err(SsrfError::BlockedMetadataOrSpecialIp(original));
    }

    // 2. Loopback (`::1`) & IPv6 ULA (`fc00::/7`) blocked unless `--allow-private-upstream`
    if !allow_private {
        let is_ula = (segs[0] & 0xfe00) == 0xfc00;
        if v6.is_loopback() || is_ula {
            return Err(SsrfError::BlockedPrivateOrLoopbackIp(original));
        }
    }

    Ok(())
}

/// Validates and normalizes an upstream channel `base_url` against protocol, credential,
/// IP literal, and internal/metadata hostname SSRF rules.
pub fn validate_upstream_url(
    raw_url: &str,
    allow_private: bool,
    allow_mock: bool,
) -> Result<String, SsrfError> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err(SsrfError::EmptyUrl);
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(SsrfError::InvalidUrl(
            "URL contains whitespace or control characters".to_string(),
        ));
    }

    let parsed = Url::parse(trimmed).map_err(|err| SsrfError::InvalidUrl(err.to_string()))?;

    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(SsrfError::CredentialsNotAllowed);
    }

    match parsed.scheme() {
        "mock" => {
            if !allow_mock {
                return Err(SsrfError::SchemeNotAllowed("mock".to_string()));
            }
            if parsed.fragment().is_some() {
                return Err(SsrfError::QueryOrFragmentNotAllowed);
            }
            let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
                return Err(SsrfError::MissingHost);
            };
            if host.chars().any(|c| c.is_control() || c.is_whitespace()) {
                return Err(SsrfError::InvalidUrl(
                    "invalid mock target host".to_string(),
                ));
            }

            let serialized = parsed.as_str();
            let normalized = if parsed.query().is_none() {
                serialized.trim_end_matches('/').to_string()
            } else {
                serialized.to_string()
            };
            Ok(normalized)
        }
        "http" | "https" => {
            if parsed.query().is_some() || parsed.fragment().is_some() {
                return Err(SsrfError::QueryOrFragmentNotAllowed);
            }

            match parsed.host() {
                None => return Err(SsrfError::MissingHost),
                Some(Host::Ipv4(v4)) => validate_ip_addr(IpAddr::V4(v4), allow_private)?,
                Some(Host::Ipv6(v6)) => validate_ip_addr(IpAddr::V6(v6), allow_private)?,
                Some(Host::Domain(domain)) => validate_domain_host(domain, allow_private)?,
            }

            Ok(parsed.as_str().trim_end_matches('/').to_string())
        }
        other => Err(SsrfError::SchemeNotAllowed(other.to_string())),
    }
}

pub(crate) fn validate_domain_host(raw_domain: &str, allow_private: bool) -> Result<(), SsrfError> {
    let domain = raw_domain.trim_end_matches('.').to_ascii_lowercase();
    if domain.is_empty() {
        return Err(SsrfError::MissingHost);
    }

    if let Ok(ip) = domain.parse::<IpAddr>() {
        return validate_ip_addr(ip, allow_private);
    }

    // Cloud metadata hostnames are permanently blocked regardless of `allow_private`
    if matches!(
        domain.as_str(),
        "metadata"
            | "metadata.goog"
            | "metadata.google.internal"
            | "instance-data"
            | "instance-data.ec2.internal"
    ) || domain.ends_with(".metadata.google.internal")
        || contains_wildcard_dns_metadata_ip(&domain)
    {
        return Err(SsrfError::BlockedMetadataHostname(domain));
    }

    if !allow_private
        && (domain == "localhost"
            || domain.ends_with(".localhost")
            || domain.ends_with(".local")
            || domain.ends_with(".internal")
            || domain.ends_with(".home.arpa")
            || !domain.contains('.'))
    {
        return Err(SsrfError::BlockedPrivateHostname(domain));
    }

    Ok(())
}

fn contains_wildcard_dns_metadata_ip(domain: &str) -> bool {
    let is_wildcard_dns =
        domain.ends_with(".nip.io") || domain.ends_with(".sslip.io") || domain.ends_with(".xip.io");
    is_wildcard_dns && (domain.contains("169.254.") || domain.contains("169-254-"))
}

/// Validates an upstream URL and resolves domain hostnames via an injectable `DnsResolver`,
/// verifying every resolved IP address against `validate_ip_addr` to defeat DNS rebinding.
pub async fn resolve_and_validate_with<R>(
    raw_url: &str,
    allow_private: bool,
    allow_mock: bool,
    resolver: &R,
) -> Result<ResolvedUpstreamUrl, SsrfError>
where
    R: DnsResolver + ?Sized,
{
    let normalized_url = validate_upstream_url(raw_url, allow_private, allow_mock)?;
    let parsed =
        Url::parse(&normalized_url).map_err(|err| SsrfError::InvalidUrl(err.to_string()))?;

    if parsed.scheme() == "mock" {
        let host = parsed.host_str().unwrap_or_default().to_string();
        return Ok(ResolvedUpstreamUrl {
            normalized_url,
            host,
            port: parsed.port(),
            resolved_addrs: Vec::new(),
        });
    }

    let port = parsed.port_or_known_default().unwrap_or(80);
    match parsed.host() {
        None => Err(SsrfError::MissingHost),
        Some(Host::Ipv4(v4)) => {
            let ip = IpAddr::V4(v4);
            validate_ip_addr(ip, allow_private)?;
            Ok(ResolvedUpstreamUrl {
                normalized_url,
                host: v4.to_string(),
                port: Some(port),
                resolved_addrs: vec![SocketAddr::new(ip, port)],
            })
        }
        Some(Host::Ipv6(v6)) => {
            let ip = IpAddr::V6(v6);
            validate_ip_addr(ip, allow_private)?;
            Ok(ResolvedUpstreamUrl {
                normalized_url,
                host: v6.to_string(),
                port: Some(port),
                resolved_addrs: vec![SocketAddr::new(ip, port)],
            })
        }
        Some(Host::Domain(domain)) => {
            let clean_host = domain.trim_end_matches('.').to_ascii_lowercase();
            let addrs = resolver
                .resolve(&clean_host, port)
                .await
                .map_err(|reason| SsrfError::DnsResolutionFailed {
                    host: clean_host.clone(),
                    reason,
                })?;
            if addrs.is_empty() {
                return Err(SsrfError::DnsReturnedNoAddresses { host: clean_host });
            }
            for addr in &addrs {
                validate_ip_addr(addr.ip(), allow_private)?;
            }
            Ok(ResolvedUpstreamUrl {
                normalized_url,
                host: clean_host,
                port: Some(port),
                resolved_addrs: addrs,
            })
        }
    }
}

/// Validates and resolves an upstream URL using Tokio's asynchronous system DNS resolver.
pub async fn resolve_and_validate_upstream_url(
    raw_url: &str,
    allow_private: bool,
    allow_mock: bool,
) -> Result<ResolvedUpstreamUrl, SsrfError> {
    resolve_and_validate_with(raw_url, allow_private, allow_mock, &TokioDnsResolver).await
}

/// Connect-layer DNS resolver for `reqwest::Client` that enforces `validate_domain_host` and
/// `validate_ip_addr` on every resolved socket address immediately before TCP connection setup,
/// eliminating the TOCTOU window for `TTL=0` DNS rebinding attacks.
#[derive(Clone, Debug)]
pub struct SsrfSafeDnsResolver<R = TokioDnsResolver> {
    allow_private: bool,
    allowed_proxy_host: Option<String>,
    inner: Arc<R>,
}

impl SsrfSafeDnsResolver<TokioDnsResolver> {
    pub fn new(allow_private: bool) -> Self {
        Self {
            allow_private,
            allowed_proxy_host: None,
            inner: Arc::new(TokioDnsResolver),
        }
    }
}

impl<R> SsrfSafeDnsResolver<R> {
    pub fn with_resolver(allow_private: bool, resolver: R) -> Self {
        Self {
            allow_private,
            allowed_proxy_host: None,
            inner: Arc::new(resolver),
        }
    }

    pub fn with_allowed_proxy_host(mut self, proxy_host: impl Into<String>) -> Self {
        let normalized = proxy_host
            .into()
            .trim()
            .trim_end_matches('.')
            .to_ascii_lowercase();
        if !normalized.is_empty() {
            self.allowed_proxy_host = Some(normalized);
        }
        self
    }
}

impl<R> Resolve for SsrfSafeDnsResolver<R>
where
    R: DnsResolver + 'static,
{
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let allow_private = self.allow_private;
        let allowed_proxy_host = self.allowed_proxy_host.clone();
        let inner = Arc::clone(&self.inner);

        Box::pin(async move {
            let clean_host = host.trim().trim_end_matches('.').to_ascii_lowercase();
            let effective_allow_private = allow_private
                || allowed_proxy_host
                    .as_deref()
                    .is_some_and(|ph| ph == clean_host);
            validate_domain_host(&host, effective_allow_private)?;

            let addrs = inner.resolve(&clean_host, 0).await.map_err(|reason| {
                SsrfError::DnsResolutionFailed {
                    host: clean_host.clone(),
                    reason,
                }
            })?;

            if addrs.is_empty() {
                return Err(
                    Box::new(SsrfError::DnsReturnedNoAddresses { host: clean_host })
                        as Box<dyn std::error::Error + Send + Sync>,
                );
            }

            for addr in &addrs {
                validate_ip_addr(addr.ip(), effective_allow_private)?;
            }

            let iter: Addrs = Box::new(addrs.into_iter());
            Ok::<Addrs, Box<dyn std::error::Error + Send + Sync>>(iter)
        })
    }
}

/// Walks `err` and its `.source()` chain to extract any connect-layer `SsrfError`.
pub fn contains_ssrf_error<'a>(
    err: &'a (dyn std::error::Error + 'static),
) -> Option<&'a SsrfError> {
    let mut current: Option<&'a (dyn std::error::Error + 'static)> = Some(err);
    while let Some(cause) = current {
        if let Some(ssrf_err) = cause.downcast_ref::<SsrfError>() {
            return Some(ssrf_err);
        }
        current = cause.source();
    }
    None
}

/// Builds a shared `reqwest::Client` hardened against redirect smuggling, ambient proxy bypass,
/// and connect-layer DNS rebinding. Fails closed if initialization fails.
pub fn build_ssrf_safe_http_client(allow_private: bool) -> Result<reqwest::Client, reqwest::Error> {
    build_ssrf_safe_http_client_with_resolver(allow_private, TokioDnsResolver)
}

pub fn build_ssrf_safe_http_client_with_resolver<R>(
    allow_private: bool,
    resolver: R,
) -> Result<reqwest::Client, reqwest::Error>
where
    R: DnsResolver + 'static,
{
    // Deliberately use the pure-Rust/MSVC `ring` provider so builds never require external
    // `cmake`/`nasm` (`aws-lc-sys`); rustls 0.23.48+ marks `ring::default_provider` deprecated
    // solely because `ring` omits post-quantum ML-KEM key exchange.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .pool_idle_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .dns_resolver(Arc::new(SsrfSafeDnsResolver::with_resolver(
            allow_private,
            resolver,
        )))
        .build()
}

pub fn build_ssrf_safe_proxied_http_client(
    allow_private: bool,
    proxy_url: &str,
) -> Result<reqwest::Client, reqwest::Error> {
    build_ssrf_safe_proxied_http_client_with_resolver(allow_private, proxy_url, TokioDnsResolver)
}

pub fn build_ssrf_safe_proxied_http_client_with_resolver<R>(
    allow_private: bool,
    proxy_url: &str,
    resolver: R,
) -> Result<reqwest::Client, reqwest::Error>
where
    R: DnsResolver + 'static,
{
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();

    let mut dns_resolver = SsrfSafeDnsResolver::with_resolver(allow_private, resolver);
    if let Ok(parsed) = Url::parse(proxy_url)
        && let Some(Host::Domain(domain)) = parsed.host()
    {
        dns_resolver = dns_resolver.with_allowed_proxy_host(domain);
    }

    let proxy = reqwest::Proxy::all(proxy_url)?;
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .pool_idle_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .proxy(proxy)
        .dns_resolver(Arc::new(dns_resolver))
        .build()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::collections::HashMap;

    use axum::http::StatusCode;
    use axum::response::IntoResponse;

    use super::*;

    struct StaticResolver {
        records: HashMap<String, Result<Vec<SocketAddr>, String>>,
    }

    impl StaticResolver {
        fn new() -> Self {
            Self {
                records: HashMap::new(),
            }
        }

        fn with_ips(mut self, host: &str, ips: &[&str], port: u16) -> Self {
            let addrs = ips
                .iter()
                .map(|ip| SocketAddr::new(ip.parse().unwrap(), port))
                .collect();
            self.records.insert(host.to_ascii_lowercase(), Ok(addrs));
            self
        }
    }

    impl DnsResolver for StaticResolver {
        fn resolve<'a>(&'a self, host: &'a str, _port: u16) -> BoxResolveFuture<'a> {
            let result = self
                .records
                .get(&host.to_ascii_lowercase())
                .cloned()
                .unwrap_or_else(|| Err("nxdomain".to_string()));
            Box::pin(async move { result })
        }
    }

    #[test]
    fn permanent_deadlock_on_metadata_link_local_unspecified_broadcast_and_multicast() {
        let permanently_blocked = [
            "169.254.169.254",
            "169.254.0.1",
            "169.254.255.254",
            "::ffff:169.254.169.254",
            "64:ff9b::169.254.169.254",
            "2002:a9fe:a9fe::",
            "fe80::1",
            "fd00:ec2::254",
            "100.100.100.200",
            "0.0.0.0",
            "0.1.2.3",
            "::",
            "::ffff:0.0.0.0",
            "255.255.255.255",
            "224.0.0.1",
            "ff02::1",
        ];

        for raw_ip in permanently_blocked {
            let ip: IpAddr = raw_ip.parse().unwrap();
            assert!(
                matches!(
                    validate_ip_addr(ip, false),
                    Err(SsrfError::BlockedMetadataOrSpecialIp(_))
                ),
                "expected {raw_ip} blocked when allow_private=false"
            );
            assert!(
                matches!(
                    validate_ip_addr(ip, true),
                    Err(SsrfError::BlockedMetadataOrSpecialIp(_))
                ),
                "expected {raw_ip} PERMANENTLY blocked even when allow_private=true"
            );
        }
    }

    #[test]
    fn private_loopback_cgnat_ula_and_mapped_ipv6_respect_allow_private_flag() {
        let private_or_loopback = [
            "127.0.0.1",
            "127.0.1.1",
            "::1",
            "::ffff:127.0.0.1",
            "2002:7f00:0001::",
            "10.0.0.1",
            "10.255.255.254",
            "::ffff:10.0.0.1",
            "172.16.0.1",
            "172.31.255.254",
            "192.168.1.1",
            "::ffff:192.168.1.1",
            "100.64.0.1",
            "100.127.255.254",
            "fc00::1",
            "fd12:3456:789a::1",
        ];

        for raw_ip in private_or_loopback {
            let ip: IpAddr = raw_ip.parse().unwrap();
            assert!(
                matches!(
                    validate_ip_addr(ip, false),
                    Err(SsrfError::BlockedPrivateOrLoopbackIp(_))
                ),
                "expected {raw_ip} blocked when allow_private=false"
            );
            assert!(
                validate_ip_addr(ip, true).is_ok(),
                "expected {raw_ip} allowed when allow_private=true"
            );
        }

        // Public boundary neighbors MUST be allowed even when allow_private=false
        for public_ip in [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.215.14",
            "172.15.255.254",
            "172.32.0.1",
            "100.63.255.254",
            "100.128.0.1",
            "169.253.255.255",
            "169.255.0.1",
            "2606:4700:4700::1111",
        ] {
            let ip: IpAddr = public_ip.parse().unwrap();
            assert!(
                validate_ip_addr(ip, false).is_ok(),
                "expected public IP {public_ip} allowed"
            );
        }
    }

    #[test]
    fn url_scheme_credentials_mock_and_hostname_matrix() {
        // Public HTTPS URL normalizes trailing slash cleanly
        assert_eq!(
            validate_upstream_url("  https://api.openai.com/v1/  ", false, false).unwrap(),
            "https://api.openai.com/v1"
        );
        assert_eq!(
            validate_upstream_url("https://api.deepseek.com", false, false).unwrap(),
            "https://api.deepseek.com"
        );

        // Reject non-http/https schemes and credentials
        for forbidden in [
            "file:///etc/passwd",
            "ftp://example.com/v1",
            "gopher://127.0.0.1:6379/_INFO",
            "ws://api.openai.com/v1",
            "https://user:pass@api.openai.com/v1",
            "https://admin@api.openai.com/v1",
            "https://api.openai.com/v1?evil=1",
            "https://api.openai.com/v1#frag",
            "",
            "   ",
        ] {
            assert!(
                validate_upstream_url(forbidden, false, true).is_err(),
                "expected URL '{forbidden}' to be rejected"
            );
        }

        // mock:// strictly requires allow_mock=true AND a non-empty target host
        assert!(matches!(
            validate_upstream_url("mock://deterministic", false, false),
            Err(SsrfError::SchemeNotAllowed(_))
        ));
        assert_eq!(
            validate_upstream_url("mock://deterministic", false, true).unwrap(),
            "mock://deterministic"
        );
        assert_eq!(
            validate_upstream_url("mock://slow?ttft_ms=250", false, true).unwrap(),
            "mock://slow?ttft_ms=250"
        );
        assert!(validate_upstream_url("mock://", false, true).is_err());
        assert!(validate_upstream_url("mock://user:pass@deterministic", false, true).is_err());

        // Loopback, private, octal/decimal IPv4, mapped IPv6, and localhost hostnames
        for blocked_default in [
            "http://127.0.0.1:11434/v1",
            "http://2130706433:11434/v1",
            "http://0x7f000001:11434/v1",
            "http://[::1]:11434/v1",
            "http://[::ffff:127.0.0.1]:11434/v1",
            "http://localhost:11434/v1",
            "http://ollama.localhost:11434/v1",
            "http://10.0.0.1:8000/v1",
            "http://192.168.1.1:8000/v1",
            "http://ollama:11434/v1",
        ] {
            assert!(
                validate_upstream_url(blocked_default, false, false).is_err(),
                "expected '{blocked_default}' blocked by default"
            );
            assert!(
                validate_upstream_url(blocked_default, true, false).is_ok(),
                "expected '{blocked_default}' allowed with --allow-private-upstream"
            );
        }

        // Metadata endpoints stay blocked even with allow_private=true!
        for always_blocked in [
            "http://169.254.169.254/latest/meta-data/",
            "http://[::ffff:169.254.169.254]/latest/meta-data/",
            "http://[fd00:ec2::254]/latest/meta-data/",
            "http://[fe80::1]:8080/v1",
            "http://0.0.0.0:11434/v1",
            "http://metadata.google.internal/computeMetadata/v1/",
            "http://169.254.169.254.nip.io/latest/meta-data/",
        ] {
            assert!(
                validate_upstream_url(always_blocked, true, true).is_err(),
                "expected '{always_blocked}' blocked even when allow_private=true"
            );
        }

        // ApiError conversion yields 400 SSRF_BLOCKED
        let err = validate_upstream_url("http://169.254.169.254/v1", true, false).unwrap_err();
        let api_err = ApiError::from(err);
        assert_eq!(api_err.status, StatusCode::BAD_REQUEST);
        assert_eq!(api_err.code, "SSRF_BLOCKED");
        let resp = api_err.into_response();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn dns_resolver_blocks_rebinding_to_private_or_metadata_ips() {
        let resolver = StaticResolver::new()
            .with_ips("api.public-llm.example", &["93.184.215.14"], 443)
            .with_ips(
                "rebind-local.attacker.example",
                &["93.184.215.14", "127.0.0.1"],
                443,
            )
            .with_ips("rebind-imds.attacker.example", &["169.254.169.254"], 80);

        let ok_target =
            resolve_and_validate_with("https://api.public-llm.example/v1", false, false, &resolver)
                .await
                .unwrap();
        assert_eq!(
            ok_target.normalized_url,
            "https://api.public-llm.example/v1"
        );
        assert_eq!(ok_target.resolved_addrs.len(), 1);

        // Multi-record DNS rebinding (one public + one 127.0.0.1) MUST be rejected when allow_private=false
        let rebind_err = resolve_and_validate_with(
            "https://rebind-local.attacker.example/v1",
            false,
            false,
            &resolver,
        )
        .await
        .unwrap_err();
        assert!(matches!(
            rebind_err,
            SsrfError::BlockedPrivateOrLoopbackIp(_)
        ));

        // Rebinding to 169.254.169.254 MUST be rejected EVEN when allow_private=true
        let imds_err = resolve_and_validate_with(
            "http://rebind-imds.attacker.example/v1",
            true,
            false,
            &resolver,
        )
        .await
        .unwrap_err();
        assert!(matches!(imds_err, SsrfError::BlockedMetadataOrSpecialIp(_)));

        // Unresolvable domain fails closed during connection resolution
        let nx_err = resolve_and_validate_with(
            "https://nonexistent.attacker.example/v1",
            false,
            false,
            &resolver,
        )
        .await
        .unwrap_err();
        assert!(matches!(nx_err, SsrfError::DnsResolutionFailed { .. }));
    }

    #[tokio::test]
    async fn rustls_http_client_initializes_tls_provider_and_enforces_connect_layer_ssrf_guard() {
        use std::error::Error as _;
        use tokio::io::AsyncReadExt as _;

        // 1. Default production client builds cleanly (repeatedly/idempotently) with rustls + ring
        let prod_client = build_ssrf_safe_http_client(false).unwrap();
        let prod_client_again = build_ssrf_safe_http_client(false).unwrap();
        drop(prod_client_again);

        let localhost_err = prod_client
            .get("https://localhost/v1/models")
            .send()
            .await
            .unwrap_err();
        assert!(localhost_err.is_connect());

        // 2. Custom StaticResolver with allow_private=false blocks HTTPS DNS rebinding at connect layer
        let rebind_resolver =
            StaticResolver::new().with_ips("rebind-https.attacker.example", &["127.0.0.1"], 443);
        let guarded_client =
            build_ssrf_safe_http_client_with_resolver(false, rebind_resolver).unwrap();
        let rebind_err = guarded_client
            .get("https://rebind-https.attacker.example/v1/models")
            .send()
            .await
            .unwrap_err();

        let mut cursor: Option<&(dyn std::error::Error + 'static)> = rebind_err.source();
        let mut saw_ssrf_block = false;
        while let Some(cause) = cursor {
            if let Some(ssrf_err) = cause.downcast_ref::<SsrfError>() {
                assert!(matches!(
                    ssrf_err,
                    SsrfError::BlockedPrivateOrLoopbackIp(ip) if *ip == IpAddr::V4(Ipv4Addr::LOCALHOST)
                ));
                saw_ssrf_block = true;
                break;
            }
            cursor = cause.source();
        }
        assert!(
            saw_ssrf_block,
            "expected HTTPS request to fail strictly due to SsrfSafeDnsResolver block, got: {rebind_err:?}"
        );

        // 3. When allow_private=true, HTTPS connection reaches rustls TlsConnector and emits TLS ClientHello (0x16)
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accept_task = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut first_record_header = [0_u8; 3];
            socket.read_exact(&mut first_record_header).await.unwrap();
            first_record_header
        });

        let tls_probe_resolver =
            StaticResolver::new().with_ips("tls-probe.example", &["127.0.0.1"], port);
        let private_client =
            build_ssrf_safe_http_client_with_resolver(true, tls_probe_resolver).unwrap();
        let _ = private_client
            .get(format!("https://tls-probe.example:{port}/v1/models"))
            .send()
            .await
            .unwrap_err();

        let tls_header = accept_task.await.unwrap();
        // TLS Handshake record content_type == 0x16 (22), major version == 0x03
        assert_eq!(
            tls_header[0], 0x16,
            "expected TLS ClientHello handshake record"
        );
        assert_eq!(
            tls_header[1], 0x03,
            "expected TLS record major version 0x03"
        );

        // 4. contains_ssrf_error walks reqwest::Error source chain accurately
        let found_ssrf = contains_ssrf_error(&rebind_err)
            .expect("contains_ssrf_error must find connect-layer SsrfError");
        assert!(matches!(
            found_ssrf,
            SsrfError::BlockedPrivateOrLoopbackIp(ip) if *ip == IpAddr::V4(Ipv4Addr::LOCALHOST)
        ));
    }

    #[tokio::test]
    async fn proxied_dns_resolver_allows_configured_container_proxy_host_while_blocking_private_upstreams_and_imds()
     {
        let resolver = StaticResolver::new()
            .with_ips("mihomo", &["172.18.0.2"], 7890)
            .with_ips("ollama", &["172.18.0.3"], 11434)
            .with_ips("rebind.attacker.example", &["127.0.0.1"], 443)
            .with_ips("mihomo-imds", &["169.254.169.254"], 7890);

        let dns =
            SsrfSafeDnsResolver::with_resolver(false, resolver).with_allowed_proxy_host("MIHOMO.");

        // 1. Explicitly configured container proxy host resolves cleanly even with allow_private=false
        let mihomo_addrs: Vec<SocketAddr> = dns
            .resolve("mihomo".parse().unwrap())
            .await
            .expect("configured container proxy host must be allowed")
            .collect();
        assert_eq!(mihomo_addrs.len(), 1);
        assert_eq!(
            mihomo_addrs[0].ip(),
            "172.18.0.2".parse::<IpAddr>().unwrap()
        );

        // 2. Unapproved container/private hostnames and DNS rebinding remain strictly blocked!
        assert!(dns.resolve("ollama".parse().unwrap()).await.is_err());
        assert!(
            dns.resolve("rebind.attacker.example".parse().unwrap())
                .await
                .is_err()
        );

        // 3. Even if proxy host itself resolves to cloud metadata IMDS, permanent block holds!
        let imds_resolver = StaticResolver::new().with_ips("mihomo-imds", &["169.254.169.254"], 80);
        let imds_dns = SsrfSafeDnsResolver::with_resolver(false, imds_resolver)
            .with_allowed_proxy_host("mihomo-imds");
        assert!(
            imds_dns
                .resolve("mihomo-imds".parse().unwrap())
                .await
                .is_err(),
            "IMDS IP must stay permanently blocked even for proxy host"
        );

        // 4. Synchronous upstream channel base_url validation still rejects container proxy hostname
        assert!(validate_upstream_url("http://mihomo:7890/v1", false, false).is_err());
    }
}
