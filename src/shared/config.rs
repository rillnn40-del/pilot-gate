use std::ffi::OsString;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;

use base64::Engine as _;
use clap::Parser;
use sha2::{Digest, Sha256};

const DEV_MASTER_KEY: [u8; 32] = *b"pilot-gate-local-dev-master-key!";
const DEV_ADMIN_EMAIL: &str = "admin@pilot.local";
const DEV_ADMIN_PASSWORD: &str = "pilot-admin-dev";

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
        }
    }
}

impl std::error::Error for ConfigError {}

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

    #[arg(long, env = "PILOT_DIST_DIR")]
    pub dist_dir: Option<PathBuf>,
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
    pub dist_dir: Option<PathBuf>,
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
            .field("dist_dir", &self.dist_dir)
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
            dist_dir: args.dist_dir,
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
            dist_dir: None,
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
}
