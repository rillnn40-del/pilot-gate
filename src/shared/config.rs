use std::ffi::OsString;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;

use base64::Engine as _;
use clap::Parser;
use sha2::{Digest, Sha256};
use url::{Host, Url};

const DEV_MASTER_KEY: [u8; 32] = *b"pilot-gate-local-dev-master-key!";
const DEV_ADMIN_EMAIL: &str = "admin@pilot.local";
const DEV_ADMIN_PASSWORD: &str = "pilot-admin-dev";
pub const DEFAULT_SITE_NAME: &str = "Pilot Gate";

const CLOUDFLARE_DUMMY_TURNSTILE_SITE_KEYS: &[&str] = &[
    "1x00000000000000000000AA",
    "2x00000000000000000000AB",
    "1x00000000000000000000BB",
    "2x00000000000000000000BB",
    "3x00000000000000000000FF",
];

const CLOUDFLARE_DUMMY_TURNSTILE_SECRET_KEYS: &[&str] = &[
    "1x0000000000000000000000000000000AA",
    "2x0000000000000000000000000000000AA",
    "3x0000000000000000000000000000000AA",
];

const WEAK_MASTER_KEYS: &[&str] = &[
    "changeme",
    "dev-secret",
    "secret",
    "password",
    "default",
    "default-secret",
    "pilot-dev-key",
    "replace-with-32-byte-base64-secret-from-openssl-rand",
    "12345678901234567890123456789012",
];

const WEAK_PASSWORDS: &[&str] = &[
    "changeme",
    "password",
    "password123",
    "admin",
    "admin123",
    "dev-secret",
    "12345678",
    "123456789",
    "1234567890",
    "replace-with-strong-unique-admin-password",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    Clap(String),
    MissingMasterKey,
    WeakMasterKey(&'static str),
    InvalidMasterKeyLength { actual: usize },
    InvalidAdminPath(String),
    ReservedAdminPath(String),
    MissingBootstrapAdmin(&'static str),
    InvalidAdminEmail(String),
    WeakAdminPassword(&'static str),
    InvalidTrustedProxy(String),
    InvalidOutboundProxy(String),
    InvalidMaxUserInflight(usize),
    InvalidInflightReserveNanoUsd(i64),
    InvalidLogRetentionDays(u32),
    InvalidSiteName(String),
    IncompleteTurnstileConfig(&'static str),
    InvalidTurnstileConfig(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Clap(msg) => write!(f, "{msg}"),
            Self::MissingMasterKey => write!(
                f,
                "PILOT_MASTER_KEY is required in production mode (generate with `openssl rand -base64 32` or pass `--dev` for local development)"
            ),
            Self::WeakMasterKey(reason) => write!(f, "PILOT_MASTER_KEY rejected: {reason}"),
            Self::InvalidMasterKeyLength { actual } => write!(
                f,
                "PILOT_MASTER_KEY must decode to at least 32 bytes (got {actual} bytes)"
            ),
            Self::InvalidAdminPath(path) => write!(
                f,
                "invalid admin_path '{path}': must match `/[a-zA-Z0-9_-]+`"
            ),
            Self::ReservedAdminPath(path) => write!(
                f,
                "admin_path '{path}' conflicts with reserved gateway routes (`/v1`, `/healthz`)"
            ),
            Self::MissingBootstrapAdmin(field) => write!(
                f,
                "{field} is required on initial production boot when no admin account exists"
            ),
            Self::InvalidAdminEmail(email) => {
                write!(
                    f,
                    "PILOT_ADMIN_EMAIL '{email}' is not a valid email address"
                )
            }
            Self::WeakAdminPassword(reason) => {
                write!(f, "PILOT_ADMIN_PASSWORD rejected: {reason}")
            }
            Self::InvalidTrustedProxy(entry) => write!(
                f,
                "invalid PILOT_TRUSTED_PROXIES entry '{entry}': expected IPv4/IPv6 address or CIDR"
            ),
            Self::InvalidOutboundProxy(reason) => {
                write!(f, "invalid PILOT_OUTBOUND_PROXY: {reason}")
            }
            Self::InvalidMaxUserInflight(val) => write!(
                f,
                "PILOT_MAX_USER_INFLIGHT ({val}) must be between 1 and 1024"
            ),
            Self::InvalidInflightReserveNanoUsd(val) => write!(
                f,
                "PILOT_INFLIGHT_RESERVE_NANO_USD ({val}) must be between 0 and 1_000_000_000_000"
            ),
            Self::InvalidLogRetentionDays(val) => write!(
                f,
                "PILOT_LOG_RETENTION_DAYS ({val}) must be between 0 and 3650"
            ),
            Self::InvalidSiteName(reason) => write!(f, "invalid PILOT_SITE_NAME: {reason}"),
            Self::IncompleteTurnstileConfig(missing) => write!(
                f,
                "incomplete Turnstile configuration: {missing} must be set when the paired Turnstile key is configured"
            ),
            Self::InvalidTurnstileConfig(reason) => {
                write!(f, "invalid Turnstile configuration: {reason}")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpCidr {
    V4 {
        network: u32,
        mask: u32,
        prefix_len: u8,
    },
    V6 {
        network: u128,
        mask: u128,
        prefix_len: u8,
    },
}

pub fn normalize_peer_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
    }
}

impl IpCidr {
    pub fn parse(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(raw.to_string());
        }

        let (addr_part, prefix_opt) = match trimmed.split_once('/') {
            Some((addr, prefix)) => {
                if prefix.is_empty() || prefix.contains('/') {
                    return Err(trimmed.to_string());
                }
                let parsed_prefix = prefix.parse::<u8>().map_err(|_| trimmed.to_string())?;
                (addr.trim(), Some(parsed_prefix))
            }
            None => (trimmed, None),
        };

        let raw_ip = addr_part
            .parse::<IpAddr>()
            .map_err(|_| trimmed.to_string())?;

        match raw_ip {
            IpAddr::V4(v4) => Self::from_v4(v4, prefix_opt.unwrap_or(32), trimmed),
            IpAddr::V6(v6) => {
                if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                    match prefix_opt {
                        None => return Self::from_v4(mapped_v4, 32, trimmed),
                        Some(p) if (96..=128).contains(&p) => {
                            return Self::from_v4(mapped_v4, p - 96, trimmed);
                        }
                        Some(p) if p > 128 => return Err(trimmed.to_string()),
                        Some(_) => {}
                    }
                }
                Self::from_v6(v6, prefix_opt.unwrap_or(128), trimmed)
            }
        }
    }

    fn from_v4(v4: Ipv4Addr, prefix_len: u8, raw_for_err: &str) -> Result<Self, String> {
        if prefix_len > 32 {
            return Err(raw_for_err.to_string());
        }
        let mask = if prefix_len == 0 {
            0_u32
        } else {
            u32::MAX << (32 - prefix_len)
        };
        let network = u32::from(v4) & mask;
        Ok(Self::V4 {
            network,
            mask,
            prefix_len,
        })
    }

    fn from_v6(v6: Ipv6Addr, prefix_len: u8, raw_for_err: &str) -> Result<Self, String> {
        if prefix_len > 128 {
            return Err(raw_for_err.to_string());
        }
        let mask = if prefix_len == 0 {
            0_u128
        } else {
            u128::MAX << (128 - prefix_len)
        };
        let network = u128::from(v6) & mask;
        Ok(Self::V6 {
            network,
            mask,
            prefix_len,
        })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self, normalize_peer_ip(ip)) {
            (Self::V4 { network, mask, .. }, IpAddr::V4(v4)) => (u32::from(v4) & *mask) == *network,
            (Self::V6 { network, mask, .. }, IpAddr::V6(v6)) => {
                (u128::from(v6) & *mask) == *network
            }
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapAdmin {
    pub email: String,
    pub password: String,
}

#[derive(Parser, Debug, Clone)]
#[command(
    name = "pilot-gate",
    about = "Lightweight OpenAI-compatible LLM gateway"
)]
pub struct CliArgs {
    #[arg(long, default_value_t = false)]
    pub dev: bool,

    #[arg(long, env = "PILOT_BIND_ADDR", default_value = "127.0.0.1:8080")]
    pub bind_addr: SocketAddr,

    #[arg(
        long,
        env = "PILOT_DATABASE_URL",
        default_value = "sqlite://pilot-gate.db?mode=rwc"
    )]
    pub database_url: String,

    #[arg(long, env = "PILOT_ADMIN_PATH", default_value = "/console")]
    pub admin_path: String,

    #[arg(long, env = "PILOT_MASTER_KEY", hide_env_values = true)]
    pub master_key: Option<String>,

    #[arg(long, env = "PILOT_ADMIN_EMAIL")]
    pub admin_email: Option<String>,

    #[arg(long, env = "PILOT_ADMIN_PASSWORD", hide_env_values = true)]
    pub admin_password: Option<String>,

    #[arg(long, env = "PILOT_COOKIE_SECURE")]
    pub cookie_secure: Option<bool>,

    #[arg(long, env = "PILOT_ALLOW_PRIVATE_UPSTREAM", default_value_t = false)]
    pub allow_private_upstream: bool,

    #[arg(long, env = "PILOT_OUTBOUND_PROXY", hide_env_values = true)]
    pub outbound_proxy: Option<String>,

    #[arg(long, env = "PILOT_DIST_DIR")]
    pub dist_dir: Option<PathBuf>,

    #[arg(long, env = "PILOT_TRUSTED_PROXIES")]
    pub trusted_proxies: Option<String>,

    #[arg(long, env = "PILOT_MAX_USER_INFLIGHT", default_value_t = 16)]
    pub max_user_inflight: usize,

    #[arg(
        long,
        env = "PILOT_INFLIGHT_RESERVE_NANO_USD",
        default_value_t = 10_000_000,
        allow_hyphen_values = true
    )]
    pub inflight_reserve_nano_usd: i64,

    #[arg(long, env = "PILOT_LOG_RETENTION_DAYS", default_value_t = 30)]
    pub log_retention_days: u32,

    #[arg(long, env = "PILOT_SITE_NAME")]
    pub site_name: Option<String>,

    #[arg(long, env = "PILOT_TURNSTILE_SITE_KEY")]
    pub turnstile_site_key: Option<String>,

    #[arg(long, env = "PILOT_TURNSTILE_SECRET_KEY", hide_env_values = true)]
    pub turnstile_secret_key: Option<String>,
}

impl Default for CliArgs {
    fn default() -> Self {
        Self {
            dev: false,
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 8080)),
            database_url: "sqlite://pilot-gate.db?mode=rwc".to_string(),
            admin_path: "/console".to_string(),
            master_key: None,
            admin_email: None,
            admin_password: None,
            cookie_secure: None,
            allow_private_upstream: false,
            outbound_proxy: None,
            dist_dir: None,
            trusted_proxies: None,
            max_user_inflight: 16,
            inflight_reserve_nano_usd: 10_000_000,
            log_retention_days: 30,
            site_name: None,
            turnstile_site_key: None,
            turnstile_secret_key: None,
        }
    }
}

#[derive(Clone)]
pub struct AppConfig {
    pub dev: bool,
    pub bind_addr: SocketAddr,
    pub database_url: String,
    pub admin_path: String,
    pub master_key: [u8; 32],
    pub admin_email: Option<String>,
    pub admin_password: Option<String>,
    pub cookie_secure: bool,
    pub allow_private_upstream: bool,
    pub outbound_proxy: Option<String>,
    pub dist_dir: Option<PathBuf>,
    pub trusted_proxies: Vec<IpCidr>,
    pub max_user_inflight: usize,
    pub inflight_reserve_nano_usd: i64,
    pub log_retention_days: u32,
    pub site_name: String,
    pub turnstile_site_key: Option<String>,
    pub turnstile_secret_key: Option<String>,
}

impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppConfig")
            .field("dev", &self.dev)
            .field("bind_addr", &self.bind_addr)
            .field("database_url", &self.database_url)
            .field("admin_path", &self.admin_path)
            .field("master_key", &"[REDACTED]")
            .field("admin_email", &self.admin_email)
            .field(
                "admin_password",
                &self.admin_password.as_ref().map(|_| "[REDACTED]"),
            )
            .field("cookie_secure", &self.cookie_secure)
            .field("allow_private_upstream", &self.allow_private_upstream)
            .field(
                "outbound_proxy",
                &self
                    .outbound_proxy
                    .as_deref()
                    .map(redact_proxy_url_for_debug),
            )
            .field("dist_dir", &self.dist_dir)
            .field("trusted_proxies", &self.trusted_proxies)
            .field("max_user_inflight", &self.max_user_inflight)
            .field("inflight_reserve_nano_usd", &self.inflight_reserve_nano_usd)
            .field("log_retention_days", &self.log_retention_days)
            .field("site_name", &self.site_name)
            .field("turnstile_site_key", &self.turnstile_site_key)
            .field(
                "turnstile_secret_key",
                &self.turnstile_secret_key.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl AppConfig {
    pub fn from_env_and_args() -> Result<Self, ConfigError> {
        let args = CliArgs::try_parse().map_err(|err| ConfigError::Clap(err.to_string()))?;
        Self::from_cli_args(args)
    }

    pub fn parse_from<I, T>(itr: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = T>,
        T: Into<OsString> + Clone,
    {
        let args =
            CliArgs::try_parse_from(itr).map_err(|err| ConfigError::Clap(err.to_string()))?;
        Self::from_cli_args(args)
    }

    pub fn from_cli_args(args: CliArgs) -> Result<Self, ConfigError> {
        let admin_path = normalize_admin_path(&args.admin_path)?;
        let master_key = parse_master_key(args.master_key.as_deref(), args.dev)?;
        let trusted_proxies = parse_trusted_proxies(args.trusted_proxies.as_deref())?;
        let outbound_proxy = parse_outbound_proxy(args.outbound_proxy.as_deref())?;
        if !(1..=1_024).contains(&args.max_user_inflight) {
            return Err(ConfigError::InvalidMaxUserInflight(args.max_user_inflight));
        }
        if !(0..=1_000_000_000_000).contains(&args.inflight_reserve_nano_usd) {
            return Err(ConfigError::InvalidInflightReserveNanoUsd(
                args.inflight_reserve_nano_usd,
            ));
        }
        if args.log_retention_days > 3_650 {
            return Err(ConfigError::InvalidLogRetentionDays(
                args.log_retention_days,
            ));
        }
        let site_name = parse_site_name(args.site_name.as_deref())?;
        let (turnstile_site_key, turnstile_secret_key) = parse_turnstile_config(
            args.turnstile_site_key.as_deref(),
            args.turnstile_secret_key.as_deref(),
            args.dev,
        )?;
        let cookie_secure = args.cookie_secure.unwrap_or(!args.dev);

        let admin_email = non_empty_trimmed(args.admin_email).or_else(|| {
            if args.dev {
                Some(DEV_ADMIN_EMAIL.to_string())
            } else {
                None
            }
        });
        let admin_password = non_empty_trimmed(args.admin_password).or_else(|| {
            if args.dev {
                Some(DEV_ADMIN_PASSWORD.to_string())
            } else {
                None
            }
        });

        Ok(Self {
            dev: args.dev,
            bind_addr: args.bind_addr,
            database_url: args.database_url,
            admin_path,
            master_key,
            admin_email,
            admin_password,
            cookie_secure,
            allow_private_upstream: args.allow_private_upstream,
            outbound_proxy,
            dist_dir: args.dist_dir,
            trusted_proxies,
            max_user_inflight: args.max_user_inflight,
            inflight_reserve_nano_usd: args.inflight_reserve_nano_usd,
            log_retention_days: args.log_retention_days,
            site_name,
            turnstile_site_key,
            turnstile_secret_key,
        })
    }

    pub fn validate_bootstrap_admin(
        &self,
        has_existing_admin: bool,
    ) -> Result<Option<BootstrapAdmin>, ConfigError> {
        let email = non_empty_trimmed(self.admin_email.clone());
        let password = non_empty_trimmed(self.admin_password.clone());

        match (email, password) {
            (None, None) if has_existing_admin && !self.dev => Ok(None),
            (None, _) => Err(ConfigError::MissingBootstrapAdmin("PILOT_ADMIN_EMAIL")),
            (Some(_), None) => Err(ConfigError::MissingBootstrapAdmin("PILOT_ADMIN_PASSWORD")),
            (Some(email), Some(password)) => {
                if !is_valid_email(&email) {
                    return Err(ConfigError::InvalidAdminEmail(email));
                }
                if !self.dev {
                    validate_admin_password(&password)?;
                }
                Ok(Some(BootstrapAdmin { email, password }))
            }
        }
    }
}

fn parse_site_name(raw: Option<&str>) -> Result<String, ConfigError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(DEFAULT_SITE_NAME.to_string());
    };
    if trimmed.chars().count() > 64 {
        return Err(ConfigError::InvalidSiteName(
            "must not exceed 64 characters".to_string(),
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ConfigError::InvalidSiteName(
            "must not contain control characters".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

fn parse_turnstile_config(
    site_raw: Option<&str>,
    secret_raw: Option<&str>,
    dev_mode: bool,
) -> Result<(Option<String>, Option<String>), ConfigError> {
    let site = site_raw.map(str::trim).filter(|s| !s.is_empty());
    let secret = secret_raw.map(str::trim).filter(|s| !s.is_empty());

    match (site, secret) {
        (None, None) => Ok((None, None)),
        (Some(_), None) => Err(ConfigError::IncompleteTurnstileConfig(
            "PILOT_TURNSTILE_SECRET_KEY",
        )),
        (None, Some(_)) => Err(ConfigError::IncompleteTurnstileConfig(
            "PILOT_TURNSTILE_SITE_KEY",
        )),
        (Some(site_key), Some(secret_key)) => {
            if site_key.len() > 128
                || !site_key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                return Err(ConfigError::InvalidTurnstileConfig(
                    "PILOT_TURNSTILE_SITE_KEY must contain only ASCII [A-Za-z0-9._-] (max 128 bytes)"
                        .to_string(),
                ));
            }
            if secret_key.len() > 256 || secret_key.chars().any(|c| !c.is_ascii_graphic()) {
                return Err(ConfigError::InvalidTurnstileConfig(
                    "PILOT_TURNSTILE_SECRET_KEY must contain only printable non-whitespace ASCII (max 256 bytes)"
                        .to_string(),
                ));
            }
            if !dev_mode
                && (CLOUDFLARE_DUMMY_TURNSTILE_SITE_KEYS.contains(&site_key)
                    || CLOUDFLARE_DUMMY_TURNSTILE_SECRET_KEYS.contains(&secret_key))
            {
                return Err(ConfigError::InvalidTurnstileConfig(
                    "Cloudflare dummy Turnstile testing keys are forbidden outside --dev mode"
                        .to_string(),
                ));
            }
            Ok((Some(site_key.to_string()), Some(secret_key.to_string())))
        }
    }
}

fn redact_proxy_url_for_debug(raw: &str) -> String {
    let Ok(mut parsed) = Url::parse(raw) else {
        return "[REDACTED_PROXY_URL]".to_string();
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        let _ = parsed.set_username("REDACTED");
        let _ = parsed.set_password(None);
    }
    parsed.as_str().trim_end_matches('/').to_string()
}

fn parse_outbound_proxy(raw: Option<&str>) -> Result<Option<String>, ConfigError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(ConfigError::InvalidOutboundProxy(
            "proxy URL must not contain whitespace or control characters".to_string(),
        ));
    }

    let parsed = Url::parse(trimmed)
        .map_err(|err| ConfigError::InvalidOutboundProxy(format!("malformed proxy URL ({err})")))?;

    if !matches!(parsed.scheme(), "http" | "https" | "socks5" | "socks5h") {
        return Err(ConfigError::InvalidOutboundProxy(format!(
            "unsupported proxy scheme '{}' (allowed: http, https, socks5, socks5h)",
            parsed.scheme()
        )));
    }

    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(ConfigError::InvalidOutboundProxy(
            "query parameters and fragments are not allowed in proxy URL".to_string(),
        ));
    }

    match parsed.host() {
        None => {
            return Err(ConfigError::InvalidOutboundProxy(
                "proxy URL must include a valid non-empty host".to_string(),
            ));
        }
        Some(Host::Ipv4(v4)) => {
            crate::shared::ssrf::validate_ip_addr(IpAddr::V4(v4), true).map_err(|_| {
                ConfigError::InvalidOutboundProxy(
                    "proxy IP address is permanently blocked (metadata, unspecified, broadcast, or multicast)".to_string(),
                )
            })?;
        }
        Some(Host::Ipv6(v6)) => {
            crate::shared::ssrf::validate_ip_addr(IpAddr::V6(v6), true).map_err(|_| {
                ConfigError::InvalidOutboundProxy(
                    "proxy IP address is permanently blocked (metadata, unspecified, broadcast, or multicast)".to_string(),
                )
            })?;
        }
        Some(Host::Domain(domain)) => {
            if domain.trim_matches('.').is_empty() {
                return Err(ConfigError::InvalidOutboundProxy(
                    "proxy URL must include a valid non-empty host".to_string(),
                ));
            }
            crate::shared::ssrf::validate_domain_host(domain, true).map_err(|_| {
                ConfigError::InvalidOutboundProxy(
                    "proxy hostname is permanently blocked".to_string(),
                )
            })?;
        }
    }

    Ok(Some(parsed.as_str().trim_end_matches('/').to_string()))
}

fn parse_trusted_proxies(raw: Option<&str>) -> Result<Vec<IpCidr>, ConfigError> {
    let Some(s) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for item in s.split(',') {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            return Err(ConfigError::InvalidTrustedProxy(String::new()));
        }
        let cidr = IpCidr::parse(trimmed).map_err(ConfigError::InvalidTrustedProxy)?;
        out.push(cidr);
    }
    Ok(out)
}

pub fn normalize_admin_path(raw: &str) -> Result<String, ConfigError> {
    let trimmed = raw.trim_end_matches('/');
    let Some(segment) = trimmed.strip_prefix('/') else {
        return Err(ConfigError::InvalidAdminPath(raw.to_string()));
    };

    if segment.is_empty()
        || !segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(ConfigError::InvalidAdminPath(raw.to_string()));
    }

    if segment.eq_ignore_ascii_case("v1") || segment.eq_ignore_ascii_case("healthz") {
        return Err(ConfigError::ReservedAdminPath(trimmed.to_string()));
    }

    Ok(trimmed.to_string())
}

fn non_empty_trimmed(val: Option<String>) -> Option<String> {
    val.and_then(|s| {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn is_all_same_byte(bytes: &[u8]) -> bool {
    let Some((&first, rest)) = bytes.split_first() else {
        return false;
    };
    rest.iter().all(|&b| b == first)
}

fn parse_master_key(raw: Option<&str>, dev: bool) -> Result<[u8; 32], ConfigError> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return if dev {
            Ok(DEV_MASTER_KEY)
        } else {
            Err(ConfigError::MissingMasterKey)
        };
    };

    if WEAK_MASTER_KEYS
        .iter()
        .any(|weak| trimmed.eq_ignore_ascii_case(weak))
    {
        return Err(ConfigError::WeakMasterKey(
            "known placeholder or default secret is forbidden",
        ));
    }

    if trimmed.len() >= 8 && is_all_same_byte(trimmed.as_bytes()) {
        return Err(ConfigError::WeakMasterKey(
            "repeating single-character key lacks entropy",
        ));
    }

    let decoded = decode_key_material(trimmed);
    if decoded.len() < 32 {
        return Err(ConfigError::InvalidMasterKeyLength {
            actual: decoded.len(),
        });
    }

    if is_all_same_byte(&decoded) {
        return Err(ConfigError::WeakMasterKey(
            "decoded master key bytes are all identical",
        ));
    }

    if let Ok(exact) = <[u8; 32]>::try_from(decoded.as_slice()) {
        Ok(exact)
    } else {
        let digest = Sha256::digest(&decoded);
        let mut out = [0_u8; 32];
        out.copy_from_slice(&digest);
        Ok(out)
    }
}

fn decode_key_material(trimmed: &str) -> Vec<u8> {
    if trimmed.len() >= 64
        && trimmed.len().is_multiple_of(2)
        && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
        && let Ok(bytes) = hex::decode(trimmed)
    {
        return bytes;
    }

    if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
        return bytes;
    }
    if let Ok(bytes) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(trimmed) {
        return bytes;
    }

    trimmed.as_bytes().to_vec()
}

fn is_valid_email(email: &str) -> bool {
    if email.bytes().any(|b| b.is_ascii_whitespace()) {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

pub fn is_weak_password(password: &str) -> bool {
    WEAK_PASSWORDS
        .iter()
        .any(|weak| password.eq_ignore_ascii_case(weak))
        || (password.len() >= 8 && is_all_same_byte(password.as_bytes()))
}

fn validate_admin_password(password: &str) -> Result<(), ConfigError> {
    if WEAK_PASSWORDS
        .iter()
        .any(|weak| password.eq_ignore_ascii_case(weak))
    {
        return Err(ConfigError::WeakAdminPassword(
            "known weak or placeholder password is forbidden",
        ));
    }
    if password.chars().count() < 8 {
        return Err(ConfigError::WeakAdminPassword(
            "password must be at least 8 characters",
        ));
    }
    if is_all_same_byte(password.as_bytes()) {
        return Err(ConfigError::WeakAdminPassword(
            "repeating single-character password lacks entropy",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn prod_base_args() -> CliArgs {
        CliArgs {
            dev: false,
            bind_addr: "127.0.0.1:8080".parse().unwrap(),
            database_url: "sqlite::memory:".to_string(),
            admin_path: "/console".to_string(),
            master_key: Some("MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY=".to_string()),
            admin_email: Some("admin@pilot.example".to_string()),
            admin_password: Some("StrongProdPass#2026".to_string()),
            cookie_secure: None,
            allow_private_upstream: false,
            outbound_proxy: None,
            dist_dir: None,
            trusted_proxies: None,
            max_user_inflight: 16,
            inflight_reserve_nano_usd: 10_000_000,
            log_retention_days: 30,
            site_name: None,
            turnstile_site_key: None,
            turnstile_secret_key: None,
        }
    }

    #[test]
    fn prod_fails_closed_when_master_key_missing() {
        let mut args = prod_base_args();
        args.master_key = None;
        let err = AppConfig::from_cli_args(args).unwrap_err();
        assert_eq!(err, ConfigError::MissingMasterKey);
    }

    #[test]
    fn prod_rejects_short_or_weak_master_keys() {
        for weak in [
            "changeme",
            "dev-secret",
            "replace-with-32-byte-base64-secret-from-openssl-rand",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        ] {
            let mut args = prod_base_args();
            args.master_key = Some(weak.to_string());
            let res = AppConfig::from_cli_args(args);
            assert!(
                matches!(res, Err(ConfigError::WeakMasterKey(_))),
                "expected WeakMasterKey for {weak}, got {res:?}"
            );
        }

        // 24 bytes encoded in Base64 (32 chars string, but decodes to 24 bytes < 32)
        let mut short_b64 = prod_base_args();
        short_b64.master_key = Some("MTIzNDU2Nzg5MDEyMzQ1Njc4OTAxMjM0".to_string());
        assert_eq!(
            AppConfig::from_cli_args(short_b64).unwrap_err(),
            ConfigError::InvalidMasterKeyLength { actual: 24 }
        );

        // Raw short non-base64 string
        let mut short_raw = prod_base_args();
        short_raw.master_key = Some("too-short-key!".to_string());
        assert_eq!(
            AppConfig::from_cli_args(short_raw).unwrap_err(),
            ConfigError::InvalidMasterKeyLength { actual: 14 }
        );
    }

    #[test]
    fn prod_accepts_32_byte_base64_and_hex_master_keys() {
        let b64_cfg = AppConfig::from_cli_args(prod_base_args()).unwrap();
        assert_eq!(&b64_cfg.master_key, b"0123456789abcdef0123456789abcdef");
        assert!(b64_cfg.cookie_secure);

        let mut hex_args = prod_base_args();
        hex_args.master_key =
            Some("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f".to_string());
        let hex_cfg = AppConfig::from_cli_args(hex_args).unwrap();
        assert_eq!(hex_cfg.master_key[0], 0x00);
        assert_eq!(hex_cfg.master_key[31], 0x1f);
    }

    #[test]
    fn admin_path_normalizes_trailing_slash_and_rejects_invalid_or_reserved() {
        assert_eq!(normalize_admin_path("/console").unwrap(), "/console");
        assert_eq!(normalize_admin_path("/console/").unwrap(), "/console");
        assert_eq!(
            normalize_admin_path("/ops_panel-2///").unwrap(),
            "/ops_panel-2"
        );

        for invalid in ["", "/", "console", "/nested/path", "/bad$char", "/.."] {
            assert!(
                matches!(
                    normalize_admin_path(invalid),
                    Err(ConfigError::InvalidAdminPath(_))
                ),
                "expected InvalidAdminPath for '{invalid}'"
            );
        }

        for reserved in ["/v1", "/v1/", "/V1", "/healthz", "/healthz/"] {
            assert!(
                matches!(
                    normalize_admin_path(reserved),
                    Err(ConfigError::ReservedAdminPath(_))
                ),
                "expected ReservedAdminPath for '{reserved}'"
            );
        }
    }

    #[test]
    fn bootstrap_admin_validation_enforces_fail_closed_in_prod() {
        let mut missing_email = prod_base_args();
        missing_email.admin_email = None;
        let cfg = AppConfig::from_cli_args(missing_email).unwrap();
        assert!(matches!(
            cfg.validate_bootstrap_admin(false),
            Err(ConfigError::MissingBootstrapAdmin("PILOT_ADMIN_EMAIL"))
        ));

        let mut neither = prod_base_args();
        neither.admin_email = None;
        neither.admin_password = None;
        let cfg_existing = AppConfig::from_cli_args(neither).unwrap();
        assert_eq!(cfg_existing.validate_bootstrap_admin(true).unwrap(), None);

        let mut bad_email = prod_base_args();
        bad_email.admin_email = Some("not-an-email".to_string());
        let cfg_bad_email = AppConfig::from_cli_args(bad_email).unwrap();
        assert!(matches!(
            cfg_bad_email.validate_bootstrap_admin(false),
            Err(ConfigError::InvalidAdminEmail(_))
        ));

        let mut weak_pw = prod_base_args();
        weak_pw.admin_password = Some("changeme".to_string());
        let cfg_weak_pw = AppConfig::from_cli_args(weak_pw).unwrap();
        assert!(matches!(
            cfg_weak_pw.validate_bootstrap_admin(false),
            Err(ConfigError::WeakAdminPassword(_))
        ));

        let valid_cfg = AppConfig::from_cli_args(prod_base_args()).unwrap();
        let admin = valid_cfg.validate_bootstrap_admin(false).unwrap().unwrap();
        assert_eq!(admin.email, "admin@pilot.example");
    }

    #[test]
    fn dev_mode_populates_deterministic_defaults_and_redacts_debug() {
        let cfg = AppConfig::parse_from([
            "pilot-gate",
            "--dev",
            "--allow-private-upstream",
            "--admin-path",
            "/panel/",
        ])
        .unwrap();
        assert!(cfg.dev);
        assert!(cfg.allow_private_upstream);
        assert!(!cfg.cookie_secure);
        assert_eq!(cfg.admin_path, "/panel");
        assert_eq!(cfg.master_key.len(), 32);

        let admin = cfg.validate_bootstrap_admin(false).unwrap().unwrap();
        assert!(!admin.email.is_empty());
        assert!(admin.password.len() >= 12);

        let dbg_str = format!("{cfg:?}");
        assert!(dbg_str.contains("[REDACTED]"));
        assert!(!dbg_str.contains(&admin.password));
    }

    #[test]
    fn parses_ip_cidr_and_validates_stage1_runtime_guard_bounds() {
        let cidr_v4 = IpCidr::parse("10.0.0.0/8").unwrap();
        assert!(cidr_v4.contains("10.1.2.3".parse().unwrap()));
        assert!(cidr_v4.contains("::ffff:10.0.0.5".parse().unwrap()));
        assert!(!cidr_v4.contains("11.0.0.1".parse().unwrap()));

        let single_loopback = IpCidr::parse("127.0.0.1").unwrap();
        assert!(single_loopback.contains("127.0.0.1".parse().unwrap()));
        assert!(single_loopback.contains("::ffff:127.0.0.1".parse().unwrap()));
        assert!(!single_loopback.contains("127.0.0.2".parse().unwrap()));

        let cidr_172 = IpCidr::parse("172.16.0.0/12").unwrap();
        assert!(cidr_172.contains("172.31.255.254".parse().unwrap()));
        assert!(!cidr_172.contains("172.32.0.1".parse().unwrap()));

        let cidr_v6 = IpCidr::parse("fc00::/7").unwrap();
        assert!(cidr_v6.contains("fd12:3456::1".parse().unwrap()));
        assert!(!cidr_v6.contains("2001:db8::1".parse().unwrap()));

        let single_v6 = IpCidr::parse("::1").unwrap();
        assert!(single_v6.contains("::1".parse().unwrap()));

        for bad in [
            "",
            "not-an-ip",
            "10.0.0.1/33",
            "::1/129",
            "10.0.0.1/abc",
            "10.0.0.1/8/16",
        ] {
            assert!(
                IpCidr::parse(bad).is_err(),
                "expected '{bad}' to fail IpCidr::parse"
            );
        }

        let mut bad_proxy_args = prod_base_args();
        bad_proxy_args.trusted_proxies = Some("127.0.0.1/8, invalid-cidr".to_string());
        assert_eq!(
            AppConfig::from_cli_args(bad_proxy_args).unwrap_err(),
            ConfigError::InvalidTrustedProxy("invalid-cidr".to_string())
        );

        let mut ok_proxy_args = prod_base_args();
        ok_proxy_args.trusted_proxies = Some(" 127.0.0.1/8 , ::1 , 10.0.0.0/8 ".to_string());
        let ok_cfg = AppConfig::from_cli_args(ok_proxy_args).unwrap();
        assert_eq!(ok_cfg.trusted_proxies.len(), 3);

        for bad_inflight in [0_usize, 1025] {
            let mut a = prod_base_args();
            a.max_user_inflight = bad_inflight;
            assert_eq!(
                AppConfig::from_cli_args(a).unwrap_err(),
                ConfigError::InvalidMaxUserInflight(bad_inflight)
            );
        }

        for bad_reserve in [-1_i64, 1_000_000_000_001] {
            let mut a = prod_base_args();
            a.inflight_reserve_nano_usd = bad_reserve;
            assert_eq!(
                AppConfig::from_cli_args(a).unwrap_err(),
                ConfigError::InvalidInflightReserveNanoUsd(bad_reserve)
            );
        }

        let mut bad_ret = prod_base_args();
        bad_ret.log_retention_days = 3651;
        assert_eq!(
            AppConfig::from_cli_args(bad_ret).unwrap_err(),
            ConfigError::InvalidLogRetentionDays(3651)
        );
    }

    #[test]
    fn outbound_proxy_validates_schemes_hosts_and_redacts_credentials_in_errors_and_debug() {
        let mut blank_args = prod_base_args();
        blank_args.outbound_proxy = Some("   ".to_string());
        assert_eq!(
            AppConfig::from_cli_args(blank_args).unwrap().outbound_proxy,
            None
        );

        for valid_proxy in [
            "http://127.0.0.1:7890",
            "https://proxy.corp.example:8443",
            "socks5://127.0.0.1:1080",
            "socks5h://user:SuperSecretProxyPass123@mihomo:7890",
        ] {
            let mut args = prod_base_args();
            args.outbound_proxy = Some(valid_proxy.to_string());
            let cfg = AppConfig::from_cli_args(args)
                .unwrap_or_else(|e| panic!("expected '{valid_proxy}' valid, got {e}"));
            assert!(cfg.outbound_proxy.is_some());
            let dbg = format!("{cfg:?}");
            assert!(
                !dbg.contains("SuperSecretProxyPass123"),
                "Debug output leaked proxy password: {dbg}"
            );
        }

        for bad_proxy in [
            "ftp://user:SuperSecretProxyPass123@127.0.0.1:21",
            "mock://user:SuperSecretProxyPass123@proxy",
            "://user:SuperSecretProxyPass123@127.0.0.1:7890",
            "http://",
            "socks5h://mihomo:7890?leak=SuperSecretProxyPass123",
            "http://169.254.169.254:80",
        ] {
            let mut args = prod_base_args();
            args.outbound_proxy = Some(bad_proxy.to_string());
            let err = AppConfig::from_cli_args(args)
                .expect_err(&format!("expected '{bad_proxy}' to fail validation"));
            assert!(
                matches!(err, ConfigError::InvalidOutboundProxy(_)),
                "expected InvalidOutboundProxy for '{bad_proxy}', got {err:?}"
            );
            let rendered = err.to_string();
            assert!(
                !rendered.contains("SuperSecretProxyPass123"),
                "error display leaked proxy secret for '{bad_proxy}': {rendered}"
            );
        }
    }

    #[test]
    fn site_name_defaults_validates_and_trims() {
        let default_cfg = AppConfig::from_cli_args(prod_base_args()).unwrap();
        assert_eq!(default_cfg.site_name, "Pilot Gate");

        let mut custom = prod_base_args();
        custom.site_name = Some("  Yuara API  ".to_string());
        let cfg = AppConfig::from_cli_args(custom).unwrap();
        assert_eq!(cfg.site_name, "Yuara API");

        let mut blank = prod_base_args();
        blank.site_name = Some("   ".to_string());
        assert_eq!(
            AppConfig::from_cli_args(blank).unwrap().site_name,
            "Pilot Gate"
        );

        let mut ctrl = prod_base_args();
        ctrl.site_name = Some("Yuara\nAPI".to_string());
        assert!(matches!(
            AppConfig::from_cli_args(ctrl).unwrap_err(),
            ConfigError::InvalidSiteName(_)
        ));

        let mut too_long = prod_base_args();
        too_long.site_name = Some("A".repeat(65));
        assert!(matches!(
            AppConfig::from_cli_args(too_long).unwrap_err(),
            ConfigError::InvalidSiteName(_)
        ));
    }

    #[test]
    fn turnstile_config_requires_pair_validates_charset_and_redacts_secret() {
        // Both unset -> disabled
        let off = AppConfig::from_cli_args(prod_base_args()).unwrap();
        assert_eq!(off.turnstile_site_key, None);
        assert_eq!(off.turnstile_secret_key, None);

        // Only site key -> fail-closed
        let mut only_site = prod_base_args();
        only_site.turnstile_site_key = Some("0x4AAAAAAA_valid_site_key".to_string());
        assert!(matches!(
            AppConfig::from_cli_args(only_site).unwrap_err(),
            ConfigError::IncompleteTurnstileConfig(_)
        ));

        // Only secret key -> fail-closed
        let mut only_secret = prod_base_args();
        only_secret.turnstile_secret_key = Some("0x4AAAAAAA_secret_value".to_string());
        assert!(matches!(
            AppConfig::from_cli_args(only_secret).unwrap_err(),
            ConfigError::IncompleteTurnstileConfig(_)
        ));

        // Invalid characters in site key (prevents HTML attribute / CSP injection)
        for bad_site in [
            "0x4AAA\" onload=alert(1)",
            "0x4AAA; script-src 'unsafe-inline'",
            "0x4AAA\r\nX-Injected: 1",
        ] {
            let mut bad = prod_base_args();
            bad.turnstile_site_key = Some(bad_site.to_string());
            bad.turnstile_secret_key = Some("0x4AAAAAAA_valid_secret".to_string());
            assert!(matches!(
                AppConfig::from_cli_args(bad).unwrap_err(),
                ConfigError::InvalidTurnstileConfig(_)
            ));
        }

        // Valid pair -> enabled and secret redacted in Debug
        let mut valid = prod_base_args();
        valid.turnstile_site_key = Some(" 0x4AAAAAAA_Site-Key.01 ".to_string());
        valid.turnstile_secret_key = Some(" 0x4AAAAAAA_SuperSecretKey99 ".to_string());
        let cfg = AppConfig::from_cli_args(valid).unwrap();
        assert_eq!(
            cfg.turnstile_site_key.as_deref(),
            Some("0x4AAAAAAA_Site-Key.01")
        );
        assert_eq!(
            cfg.turnstile_secret_key.as_deref(),
            Some("0x4AAAAAAA_SuperSecretKey99")
        );
        let dbg = format!("{cfg:?}");
        assert!(
            !dbg.contains("SuperSecretKey99"),
            "Debug output leaked turnstile_secret_key: {dbg}"
        );

        // Production mode rejects Cloudflare always-pass/always-fail dummy testing keys
        let mut prod_dummy = prod_base_args();
        prod_dummy.turnstile_site_key = Some("1x00000000000000000000AA".to_string());
        prod_dummy.turnstile_secret_key = Some("1x0000000000000000000000000000000AA".to_string());
        assert!(matches!(
            AppConfig::from_cli_args(prod_dummy).unwrap_err(),
            ConfigError::InvalidTurnstileConfig(_)
        ));

        // Dev mode allows Cloudflare official dummy testing keys for local workflows
        let mut dev_dummy = CliArgs {
            dev: true,
            ..CliArgs::default()
        };
        dev_dummy.turnstile_site_key = Some("1x00000000000000000000AA".to_string());
        dev_dummy.turnstile_secret_key = Some("1x0000000000000000000000000000000AA".to_string());
        assert!(AppConfig::from_cli_args(dev_dummy).is_ok());
    }
}
