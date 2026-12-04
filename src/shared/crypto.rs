//! Cryptographic primitives: Argon2id password hashing, AES-256-GCM secret encryption,
//! SHA-256 digests, constant-time equality, CSPRNG token generation, and secret masking.

use std::fmt;
use std::sync::OnceLock;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use argon2::password_hash::{Error as PasswordHashError, PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, PasswordHash, Version};
use rand::Rng as _;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq as _;

pub const AES_GCM_NONCE_LEN: usize = 12;
pub const AES_GCM_TAG_LEN: usize = 16;

const ARGON2_SALT_LEN: usize = 16;
const SESSION_TOKEN_BYTES: usize = 32;
const CSRF_TOKEN_BYTES: usize = 32;
const VIRTUAL_KEY_BYTES: usize = 24;

static DUMMY_PHC_HASH: OnceLock<String> = OnceLock::new();

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CryptoError {
    InvalidArgon2Params,
    PasswordHashFailed,
    InvalidPasswordHash,
    EncryptionFailed,
    InvalidCiphertext,
    DecryptionFailed,
    InvalidUtf8Plaintext,
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArgon2Params => write!(f, "invalid Argon2id parameter configuration"),
            Self::PasswordHashFailed => write!(f, "failed to compute Argon2id password hash"),
            Self::InvalidPasswordHash => {
                write!(f, "stored password hash is malformed or unsupported")
            }
            Self::EncryptionFailed => write!(f, "AES-256-GCM encryption failed"),
            Self::InvalidCiphertext => write!(f, "ciphertext blob is shorter than nonce + GCM tag"),
            Self::DecryptionFailed => write!(f, "AES-256-GCM authentication or decryption failed"),
            Self::InvalidUtf8Plaintext => write!(f, "decrypted secret is not valid UTF-8"),
        }
    }
}

impl std::error::Error for CryptoError {}

pub fn production_argon2_params() -> Result<Params, CryptoError> {
    Params::new(
        Params::DEFAULT_M_COST,
        Params::DEFAULT_T_COST,
        Params::DEFAULT_P_COST,
        Some(Params::DEFAULT_OUTPUT_LEN),
    )
    .map_err(|_| CryptoError::InvalidArgon2Params)
}

#[cfg(test)]
fn active_argon2_params() -> Result<Params, CryptoError> {
    Params::new(4_096, 1, 1, Some(Params::DEFAULT_OUTPUT_LEN))
        .map_err(|_| CryptoError::InvalidArgon2Params)
}

#[cfg(not(test))]
fn active_argon2_params() -> Result<Params, CryptoError> {
    production_argon2_params()
}

pub fn hash_password(password: &str) -> Result<String, CryptoError> {
    let params = active_argon2_params()?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);

    let mut salt = [0_u8; ARGON2_SALT_LEN];
    rand::rng().fill(&mut salt);

    let hash: PasswordHash = argon2
        .hash_password_with_salt(password.as_bytes(), &salt)
        .map_err(|_| CryptoError::PasswordHashFailed)?;
    Ok(hash.to_string())
}

pub fn verify_password(password: &str, phc_hash: &str) -> Result<bool, CryptoError> {
    let parsed = PasswordHash::new(phc_hash).map_err(|_| CryptoError::InvalidPasswordHash)?;
    match Argon2::default().verify_password(password.as_bytes(), &parsed) {
        Ok(()) => Ok(true),
        Err(PasswordHashError::PasswordInvalid) => Ok(false),
        Err(_) => Err(CryptoError::InvalidPasswordHash),
    }
}

pub fn verify_password_or_dummy(
    password: &str,
    maybe_phc_hash: Option<&str>,
) -> Result<bool, CryptoError> {
    match maybe_phc_hash {
        Some(phc_hash) => verify_password(password, phc_hash),
        None => {
            let dummy = if let Some(existing) = DUMMY_PHC_HASH.get() {
                existing.as_str()
            } else {
                let generated = hash_password("pilot-gate-anti-enumeration-dummy-secret")?;
                DUMMY_PHC_HASH.get_or_init(|| generated).as_str()
            };
            let _ = verify_password(password, dummy)?;
            Ok(false)
        }
    }
}

pub fn encrypt_secret(master_key: &[u8; 32], plaintext: &str) -> Result<Vec<u8>, CryptoError> {
    let key = Key::<Aes256Gcm>::from(*master_key);
    let cipher = Aes256Gcm::new(&key);

    let mut nonce_bytes = [0_u8; AES_GCM_NONCE_LEN];
    rand::rng().fill(&mut nonce_bytes);
    let nonce = Nonce::from(nonce_bytes);

    let ciphertext = cipher
        .encrypt(&nonce, plaintext.as_bytes())
        .map_err(|_| CryptoError::EncryptionFailed)?;

    let mut blob = Vec::with_capacity(AES_GCM_NONCE_LEN + ciphertext.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);
    Ok(blob)
}

pub fn decrypt_secret(master_key: &[u8; 32], blob: &[u8]) -> Result<String, CryptoError> {
    if blob.len() < AES_GCM_NONCE_LEN + AES_GCM_TAG_LEN {
        return Err(CryptoError::InvalidCiphertext);
    }

    let (nonce_slice, ciphertext) = blob.split_at(AES_GCM_NONCE_LEN);
    let nonce_bytes = <[u8; AES_GCM_NONCE_LEN]>::try_from(nonce_slice)
        .map_err(|_| CryptoError::InvalidCiphertext)?;
    let nonce = Nonce::from(nonce_bytes);

    let key = Key::<Aes256Gcm>::from(*master_key);
    let cipher = Aes256Gcm::new(&key);

    let plaintext_bytes = cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|_| CryptoError::DecryptionFailed)?;

    String::from_utf8(plaintext_bytes).map_err(|_| CryptoError::InvalidUtf8Plaintext)
}

pub fn sha256_hex(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    hex::encode(digest)
}

pub fn constant_time_eq(a: &str, b: &str) -> bool {
    let digest_a = Sha256::digest(a.as_bytes());
    let digest_b = Sha256::digest(b.as_bytes());
    let digests_eq = digest_a.as_slice().ct_eq(digest_b.as_slice());
    let lens_eq = a.len().ct_eq(&b.len());
    bool::from(digests_eq & lens_eq)
}

pub fn generate_session_token() -> String {
    let mut bytes = [0_u8; SESSION_TOKEN_BYTES];
    rand::rng().fill(&mut bytes);
    hex::encode(bytes)
}

pub fn generate_csrf_token() -> String {
    let mut bytes = [0_u8; CSRF_TOKEN_BYTES];
    rand::rng().fill(&mut bytes);
    hex::encode(bytes)
}

pub fn generate_virtual_key_plaintext() -> String {
    let mut bytes = [0_u8; VIRTUAL_KEY_BYTES];
    rand::rng().fill(&mut bytes);
    format!("sk-pilot-{}", hex::encode(bytes))
}

pub fn mask_secret(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix("sk-pilot-") {
        return format!("sk-pilot-{}", mask_tail_chars(rest, 4, 4));
    }
    if let Some(rest) = raw.strip_prefix("sk-") {
        return format!("sk-{}", mask_tail_chars(rest, 4, 4));
    }

    let chars: Vec<char> = raw.chars().collect();
    if chars.len() >= 12 {
        let head: String = chars[..4].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}...{tail}")
    } else if chars.len() >= 8 {
        let head: String = chars[..2].iter().collect();
        let tail: String = chars[chars.len() - 2..].iter().collect();
        format!("{head}...{tail}")
    } else if raw == "****" {
        "********".to_string()
    } else {
        "****".to_string()
    }
}

fn mask_tail_chars(rest: &str, head_len: usize, tail_len: usize) -> String {
    let chars: Vec<char> = rest.chars().collect();
    if chars.len() >= head_len + tail_len + 4 {
        let head: String = chars[..head_len].iter().collect();
        let tail: String = chars[chars.len() - tail_len..].iter().collect();
        format!("{head}...{tail}")
    } else {
        "****".to_string()
    }
}

fn percent_encode_secret(secret: &str, uppercase_hex: bool) -> String {
    let mut encoded = String::with_capacity(secret.len());
    for byte in secret.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            encoded.push(char::from(byte));
        } else if uppercase_hex {
            encoded.push_str(&format!("%{byte:02X}"));
        } else {
            encoded.push_str(&format!("%{byte:02x}"));
        }
    }
    encoded
}

fn is_sensitive_kv_key(raw_key: &str) -> bool {
    let clean = raw_key
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
        .to_ascii_lowercase();
    matches!(
        clean.as_str(),
        "key"
            | "api_key"
            | "api-key"
            | "apikey"
            | "token"
            | "access_token"
            | "secret"
            | "password"
            | "passwd"
            | "auth"
            | "authorization"
            | "sub"
            | "subscription-key"
            | "ocp-apim-subscription-key"
    )
}

fn looks_like_secret_token(word: &str, clean_probe: &str) -> bool {
    if clean_probe.starts_with("sk-")
        || word.contains("sk-")
        || clean_probe.starts_with("AIza")
        || word.contains("AIza")
        || clean_probe.starts_with("gsk_")
        || word.contains("gsk_")
        || clean_probe.starts_with("rk-")
        || clean_probe.starts_with("pk-")
        || clean_probe.starts_with("ak-")
        || clean_probe.starts_with("xoxb-")
    {
        return true;
    }

    clean_probe.len() >= 32 && clean_probe.chars().all(|c| c.is_ascii_hexdigit())
}

/// Scrubs active upstream secrets (including URL-encoded variants), `Bearer` / header credentials,
/// provider key formats (`sk-*`, `AIza*`, `gsk_*`, 32+ hex), `key=...` parameters, and raw URLs.
pub fn redact_sensitive_text(raw: &str, active_secret: Option<&str>, max_chars: usize) -> String {
    let mut scrubbed = raw.to_string();
    if let Some(sec) = active_secret.map(str::trim).filter(|s| s.len() >= 4) {
        scrubbed = scrubbed.replace(sec, "[REDACTED]");
        let upper_enc = percent_encode_secret(sec, true);
        if upper_enc != sec {
            scrubbed = scrubbed.replace(&upper_enc, "[REDACTED]");
        }
        let lower_enc = percent_encode_secret(sec, false);
        if lower_enc != sec && lower_enc != upper_enc {
            scrubbed = scrubbed.replace(&lower_enc, "[REDACTED]");
        }
    }

    let mut out = String::with_capacity(scrubbed.len().min(max_chars));
    let mut redact_next = false;

    for word in scrubbed.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }

        let clean_probe =
            word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
        let is_auth_scheme = clean_probe.eq_ignore_ascii_case("bearer")
            || clean_probe.eq_ignore_ascii_case("authorization")
            || clean_probe.eq_ignore_ascii_case("x-api-key")
            || clean_probe.eq_ignore_ascii_case("api-key");

        if is_auth_scheme {
            out.push_str(word);
            redact_next = true;
        } else if redact_next {
            out.push_str("[REDACTED]");
            redact_next = false;
        } else if word.contains("http://") || word.contains("https://") {
            out.push_str("[REDACTED_URL]");
        } else if let Some((k, v)) = word.split_once('=')
            && !v.is_empty()
            && (is_sensitive_kv_key(k)
                || looks_like_secret_token(
                    v,
                    v.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_'),
                ))
        {
            out.push_str(k);
            out.push_str("=[REDACTED]");
        } else if clean_probe.to_ascii_lowercase().starts_with("bearer") && word.contains(':') {
            out.push_str("[REDACTED]");
        } else if looks_like_secret_token(word, clean_probe) {
            out.push_str("[REDACTED_KEY]");
        } else {
            out.push_str(word);
        }

        if out.chars().count() >= max_chars {
            break;
        }
    }

    out.chars().take(max_chars).collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn argon2id_hashes_with_unique_salts_and_verifies_passwords() {
        let prod_params = production_argon2_params().unwrap();
        assert!(prod_params.m_cost() >= 19_456);
        assert!(prod_params.t_cost() >= 2);
        assert_eq!(prod_params.p_cost(), 1);

        let h1 = hash_password("correct-horse-battery-staple").unwrap();
        let h2 = hash_password("correct-horse-battery-staple").unwrap();
        assert!(h1.starts_with("$argon2id$v=19$"));
        assert_ne!(h1, h2, "each hash must generate a fresh random salt");

        assert!(verify_password("correct-horse-battery-staple", &h1).unwrap());
        assert!(verify_password("correct-horse-battery-staple", &h2).unwrap());
        assert!(!verify_password("wrong-password", &h1).unwrap());

        assert_eq!(
            verify_password("any", "not-a-valid-phc-string").unwrap_err(),
            CryptoError::InvalidPasswordHash
        );

        // Constant-time anti-enumeration helper returns Ok(false) when user is absent
        assert!(!verify_password_or_dummy("correct-horse-battery-staple", None).unwrap());
        assert!(verify_password_or_dummy("correct-horse-battery-staple", Some(&h1)).unwrap());
        assert!(!verify_password_or_dummy("wrong-password", Some(&h1)).unwrap());
    }

    #[test]
    fn aes_256_gcm_roundtrips_and_rejects_tampering_or_wrong_key() {
        let key_a = [0x42_u8; 32];
        let key_b = [0x99_u8; 32];
        let secret = "sk-proj-live-upstream-secret-key-2026-🎯";

        let blob_1 = encrypt_secret(&key_a, secret).unwrap();
        let blob_2 = encrypt_secret(&key_a, secret).unwrap();

        assert_eq!(
            blob_1.len(),
            AES_GCM_NONCE_LEN + secret.len() + AES_GCM_TAG_LEN
        );
        assert_ne!(
            &blob_1[..AES_GCM_NONCE_LEN],
            &blob_2[..AES_GCM_NONCE_LEN],
            "12-byte CSPRNG nonces must not collide"
        );
        assert_ne!(blob_1, blob_2);

        assert_eq!(decrypt_secret(&key_a, &blob_1).unwrap(), secret);
        assert_eq!(decrypt_secret(&key_a, &blob_2).unwrap(), secret);

        // Empty plaintext still produces 12-byte nonce + 16-byte tag = 28 bytes
        let empty_blob = encrypt_secret(&key_a, "").unwrap();
        assert_eq!(empty_blob.len(), AES_GCM_NONCE_LEN + AES_GCM_TAG_LEN);
        assert_eq!(decrypt_secret(&key_a, &empty_blob).unwrap(), "");

        // Wrong master key MUST fail
        assert_eq!(
            decrypt_secret(&key_b, &blob_1).unwrap_err(),
            CryptoError::DecryptionFailed
        );

        // Truncated blobs MUST fail cleanly without panicking
        assert_eq!(
            decrypt_secret(&key_a, &[]).unwrap_err(),
            CryptoError::InvalidCiphertext
        );
        assert_eq!(
            decrypt_secret(&key_a, &[0_u8; 27]).unwrap_err(),
            CryptoError::InvalidCiphertext
        );

        // Tampering any single byte (nonce, ciphertext body, or auth tag) MUST fail
        for idx in [0, 6, AES_GCM_NONCE_LEN, blob_1.len() / 2, blob_1.len() - 1] {
            let mut tampered = blob_1.clone();
            tampered[idx] ^= 0x01;
            assert_eq!(
                decrypt_secret(&key_a, &tampered).unwrap_err(),
                CryptoError::DecryptionFailed,
                "tampering byte at index {idx} must be rejected"
            );
        }
    }

    #[test]
    fn sha256_hex_and_constant_time_eq_behave_deterministically() {
        assert_eq!(
            sha256_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex("").len(), 64);

        assert!(constant_time_eq("", ""));
        assert!(constant_time_eq("csrf_abc123", "csrf_abc123"));
        assert!(!constant_time_eq("csrf_abc123", "csrf_abc124"));
        assert!(!constant_time_eq("csrf_abc123", "csrf_abc123_extra"));
        assert!(!constant_time_eq("csrf_abc123", ""));
    }

    #[test]
    fn token_generators_produce_unique_high_entropy_values() {
        let s1 = generate_session_token();
        let s2 = generate_session_token();
        assert!(s1.len() >= 64);
        assert_ne!(s1, s2);

        let c1 = generate_csrf_token();
        let c2 = generate_csrf_token();
        assert!(c1.len() >= 64);
        assert_ne!(c1, c2);

        let k1 = generate_virtual_key_plaintext();
        let k2 = generate_virtual_key_plaintext();
        assert!(k1.starts_with("sk-pilot-"));
        assert!(k1.len() >= 9 + 48);
        assert_ne!(k1, k2);
    }

    #[test]
    fn mask_secret_formats_pilot_keys_and_never_echoes_short_secrets() {
        let full_pilot = "sk-pilot-7f3a8b12c4d5e6f708192a3b4c5d9c1d";
        assert_eq!(mask_secret(full_pilot), "sk-pilot-7f3a...9c1d");

        // Short pilot key must NEVER echo full suffix
        let short_pilot = "sk-pilot-1234";
        let masked_short_pilot = mask_secret(short_pilot);
        assert_ne!(masked_short_pilot, short_pilot);
        assert!(!masked_short_pilot.contains("1234"));

        // Standard OpenAI-style upstream key
        let upstream = "sk-proj1234567890abcdef9f2a";
        assert_eq!(mask_secret(upstream), "sk-proj...9f2a");

        // Short arbitrary secrets and UTF-8 strings must never panic or echo full plaintext
        for raw in [
            "",
            "a",
            "ab",
            "****",
            "secret",
            "12345678",
            "短密钥测试",
            "这是一个很长的中文密钥字符串测试1234",
        ] {
            let masked = mask_secret(raw);
            assert!(!masked.is_empty());
            assert_ne!(masked, raw, "mask_secret leaked full secret for '{raw}'");
        }
    }
}
