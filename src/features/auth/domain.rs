use rand::Rng as _;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::shared::crypto;
use crate::shared::error::ApiError;

const INVITE_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const MAX_EMAIL_LEN: usize = 254;
const MIN_PASSWORD_CHARS: usize = 8;
pub(super) const MAX_PASSWORD_CHARS: usize = 256;
const MAX_NEW_PASSWORD_CHARS: usize = 128;
const MAX_DISPLAY_NAME_CHARS: usize = 64;
const MAX_INVITE_CODE_LEN: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    Admin,
    User,
}

impl UserRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::User => "user",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "admin" => Some(Self::Admin),
            "user" => Some(Self::User),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserStatus {
    Active,
    Disabled,
}

impl UserStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "disabled" => Some(Self::Disabled),
            _ => None,
        }
    }
}

pub(super) fn normalize_and_validate_email(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > MAX_EMAIL_LEN {
        return Err(ApiError::validation_failed("invalid email address")
            .with_field("email", "must be a valid email address"));
    }

    if trimmed
        .bytes()
        .any(|b| b.is_ascii_whitespace() || b.is_ascii_control())
    {
        return Err(ApiError::validation_failed("invalid email address")
            .with_field("email", "must not contain whitespace or control characters"));
    }

    let normalized = trimmed.to_ascii_lowercase();
    let Some((local, domain)) = normalized.split_once('@') else {
        return Err(ApiError::validation_failed("invalid email address")
            .with_field("email", "must contain '@'"));
    };

    if local.is_empty()
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || domain.contains('@')
        || !domain.contains('.')
        || domain.starts_with('.')
        || domain.ends_with('.')
        || domain.starts_with('-')
        || domain.ends_with('-')
        || domain.split('.').any(|label| label.is_empty())
    {
        return Err(ApiError::validation_failed("invalid email address")
            .with_field("email", "must be a valid email address"));
    }

    Ok(normalized)
}

pub(super) fn validate_password_length(password: &str) -> Result<(), ApiError> {
    let count = password.chars().count();
    if count < MIN_PASSWORD_CHARS {
        return Err(
            ApiError::validation_failed("password must be at least 8 characters")
                .with_field("password", "must be at least 8 characters"),
        );
    }
    if count > MAX_PASSWORD_CHARS {
        return Err(
            ApiError::validation_failed("password must not exceed 256 characters")
                .with_field("password", "must not exceed 256 characters"),
        );
    }
    Ok(())
}

pub(super) fn validate_new_password(password: &str, field: &str) -> Result<(), ApiError> {
    let count = password.chars().count();
    if !(MIN_PASSWORD_CHARS..=MAX_NEW_PASSWORD_CHARS).contains(&count) {
        return Err(
            ApiError::validation_failed("password must be between 8 and 128 characters")
                .with_field(field, "must be between 8 and 128 characters"),
        );
    }
    if crate::shared::config::is_weak_password(password) {
        return Err(ApiError::validation_failed(
            "password is too weak; avoid common or repeating passwords",
        )
        .with_field(field, "password is too weak"));
    }
    Ok(())
}

pub(super) fn validate_display_name(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    let count = trimmed.chars().count();
    if count == 0 {
        return Err(ApiError::validation_failed("display name is required")
            .with_field("displayName", "must not be empty"));
    }
    if count > MAX_DISPLAY_NAME_CHARS {
        return Err(ApiError::validation_failed("display name is too long")
            .with_field("displayName", "must be at most 64 characters"));
    }
    Ok(trimmed.to_string())
}

pub(super) fn normalize_invite_code(raw: &str) -> Result<String, ApiError> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();

    if cleaned.is_empty()
        || cleaned.len() > MAX_INVITE_CODE_LEN
        || !cleaned
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(ApiError::code_invalid("invite code is invalid"));
    }

    Ok(cleaned)
}

pub(super) fn generate_invite_code() -> String {
    let mut rand_bytes = [0_u8; 8];
    rand::rng().fill(&mut rand_bytes);

    let mut out = String::with_capacity(13);
    out.push_str("INV-");
    for (idx, byte) in rand_bytes.iter().enumerate() {
        if idx == 4 {
            out.push('-');
        }
        let ch = INVITE_ALPHABET[usize::from(byte & 0x1f)] as char;
        out.push(ch);
    }
    out
}

pub(super) fn verify_same_origin(
    origin_header: Option<&str>,
    referer_header: Option<&str>,
    host_header: Option<&str>,
) -> Result<(), ApiError> {
    if let Some(raw_origin) = origin_header {
        return verify_source_url_matches_host(raw_origin, host_header, true);
    }

    if let Some(raw_referer) = referer_header {
        return verify_source_url_matches_host(raw_referer, host_header, false);
    }

    Ok(())
}

fn verify_source_url_matches_host(
    raw_source: &str,
    host_header: Option<&str>,
    strict_origin_only: bool,
) -> Result<(), ApiError> {
    let source_trimmed = raw_source.trim();
    if source_trimmed.is_empty() || source_trimmed.eq_ignore_ascii_case("null") {
        return Err(ApiError::csrf_validation_failed(
            "Origin/Referer header failed same-origin validation",
        ));
    }

    let Some(raw_host) = host_header.map(str::trim).filter(|h| !h.is_empty()) else {
        return Err(ApiError::csrf_validation_failed(
            "Host header is required when Origin or Referer header is present",
        ));
    };

    if raw_host.bytes().any(|b| {
        b.is_ascii_whitespace()
            || b.is_ascii_control()
            || matches!(b, b'/' | b'\\' | b'?' | b'#' | b'@')
    }) {
        return Err(ApiError::csrf_validation_failed(
            "Host header contains invalid authority characters",
        ));
    }

    let source_url = Url::parse(source_trimmed).map_err(|_| {
        ApiError::csrf_validation_failed("Origin or Referer header is not a valid URL")
    })?;

    let scheme = source_url.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(ApiError::csrf_validation_failed(
            "Origin or Referer scheme must be http or https",
        ));
    }

    if !source_url.username().is_empty() || source_url.password().is_some() {
        return Err(ApiError::csrf_validation_failed(
            "Origin or Referer header must not contain credentials",
        ));
    }

    if strict_origin_only
        && (source_url.query().is_some()
            || source_url.fragment().is_some()
            || source_url.path() != "/")
    {
        return Err(ApiError::csrf_validation_failed(
            "Origin header must only contain scheme, host, and optional port",
        ));
    }

    let expected_url = Url::parse(&format!("{scheme}://{raw_host}"))
        .map_err(|_| ApiError::csrf_validation_failed("Host header is not a valid authority"))?;

    let Some(source_host) = source_url.host_str() else {
        return Err(ApiError::csrf_validation_failed(
            "Origin or Referer header missing host",
        ));
    };
    let Some(expected_host) = expected_url.host_str() else {
        return Err(ApiError::csrf_validation_failed("Host header missing host"));
    };

    if !source_host.eq_ignore_ascii_case(expected_host)
        || source_url.port_or_known_default() != expected_url.port_or_known_default()
    {
        return Err(ApiError::csrf_validation_failed(
            "Origin or Referer header does not match request Host",
        ));
    }

    Ok(())
}

pub(super) fn verify_csrf_token(provided: Option<&str>, expected: &str) -> Result<(), ApiError> {
    if expected.is_empty() {
        return Err(ApiError::csrf_validation_failed(
            "session CSRF token is empty",
        ));
    }

    let Some(token) = provided.map(str::trim).filter(|s| !s.is_empty()) else {
        return Err(ApiError::csrf_validation_failed(
            "missing X-CSRF-Token header",
        ));
    };

    if !crypto::constant_time_eq(token, expected) {
        return Err(ApiError::csrf_validation_failed(
            "invalid X-CSRF-Token header",
        ));
    }

    Ok(())
}

pub(super) fn utc_day_start_ms(now_ms: i64) -> i64 {
    now_ms - now_ms.rem_euclid(86_400_000)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_and_validates_email_and_password_and_display_name() {
        assert_eq!(
            normalize_and_validate_email("  Alice.Dev@Pilot.Local ").unwrap(),
            "alice.dev@pilot.local"
        );
        for invalid in [
            "",
            "plain",
            "@domain.com",
            "user@",
            "user@nodot",
            "user@.bad.com",
            "user@bad..com",
            "a b@c.com",
        ] {
            let err = normalize_and_validate_email(invalid).unwrap_err();
            assert_eq!(
                err.code, "VALIDATION_FAILED",
                "expected rejection for '{invalid}'"
            );
            assert!(err.fields.contains_key("email"));
        }

        assert!(validate_password_length("8chars!!").is_ok());
        assert!(validate_password_length("1234567").is_err());

        assert_eq!(
            validate_display_name("  Pilot User  ").unwrap(),
            "Pilot User"
        );
        assert!(validate_display_name("   ").is_err());
        assert_eq!(utc_day_start_ms(86_400_000 + 12_345), 86_400_000);
    }

    #[test]
    fn normalizes_and_generates_invite_codes() {
        assert_eq!(
            normalize_invite_code("  inv-ab12 - cd34 \n").unwrap(),
            "INV-AB12-CD34"
        );
        assert_eq!(
            normalize_invite_code("   ").unwrap_err().code,
            "CODE_INVALID"
        );

        let c1 = generate_invite_code();
        let c2 = generate_invite_code();
        assert_eq!(c1.len(), 13);
        assert!(c1.starts_with("INV-"));
        assert_eq!(&c1[8..9], "-");
        assert_ne!(c1, c2);
    }

    #[test]
    fn verifies_same_origin_and_csrf_tokens_strictly() {
        // Absent Origin and Referer headers pass same-origin precheck
        assert!(verify_same_origin(None, None, Some("127.0.0.1:8080")).is_ok());

        // Matching Origin and Host (including default ports and case-insensitive host)
        assert!(
            verify_same_origin(Some("http://127.0.0.1:8080"), None, Some("127.0.0.1:8080")).is_ok()
        );
        assert!(
            verify_same_origin(
                Some("https://Console.Example.com"),
                None,
                Some("console.example.com")
            )
            .is_ok()
        );
        assert!(
            verify_same_origin(
                Some("https://console.example.com"),
                None,
                Some("console.example.com:443")
            )
            .is_ok()
        );
        assert!(verify_same_origin(Some("http://[::1]:8080"), None, Some("[::1]:8080")).is_ok());

        // Same-origin Referer fallback when Origin is absent
        assert!(
            verify_same_origin(
                None,
                Some("http://127.0.0.1:8080/console/overview?tab=1"),
                Some("127.0.0.1:8080")
            )
            .is_ok()
        );

        // Cross-origin Origin or Referer, null Origin, missing Host, or port mismatch MUST return 403 CSRF_VALIDATION_FAILED
        for (origin, referer, host) in [
            (Some("null"), None, Some("127.0.0.1:8080")),
            (
                Some("https://evil.example.com"),
                None,
                Some("127.0.0.1:8080"),
            ),
            (Some("http://127.0.0.1:5173"), None, Some("127.0.0.1:8080")),
            (Some("http://127.0.0.1:8080"), None, None),
            (Some("javascript:alert(1)"), None, Some("127.0.0.1:8080")),
            (Some("https://evil-example.com"), None, Some("example.com")),
            (
                None,
                Some("https://evil.example.com/phish"),
                Some("127.0.0.1:8080"),
            ),
            (
                None,
                Some("http://127.0.0.1:5173/console/"),
                Some("127.0.0.1:8080"),
            ),
        ] {
            let err = verify_same_origin(origin, referer, host).unwrap_err();
            assert_eq!(err.code, "CSRF_VALIDATION_FAILED");
        }

        // Constant-time CSRF token validation
        assert!(verify_csrf_token(Some("tok_abc_123"), "tok_abc_123").is_ok());
        assert_eq!(
            verify_csrf_token(None, "tok_abc_123").unwrap_err().code,
            "CSRF_VALIDATION_FAILED"
        );
        assert_eq!(
            verify_csrf_token(Some("tok_abc_124"), "tok_abc_123")
                .unwrap_err()
                .code,
            "CSRF_VALIDATION_FAILED"
        );
        assert_eq!(
            verify_csrf_token(Some(""), "").unwrap_err().code,
            "CSRF_VALIDATION_FAILED"
        );
    }
}
