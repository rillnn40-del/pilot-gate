use std::collections::HashSet;

use crate::shared::error::{ApiError, OpenAiError};

pub(super) const MAX_KEY_NAME_CHARS: usize = 64;
pub(super) const MIN_RPM_LIMIT: i64 = 1;
pub(super) const MAX_RPM_LIMIT: i64 = 10_000;
pub(super) const MAX_ALLOWED_MODELS_COUNT: usize = 128;
pub(super) const MAX_MODEL_ID_CHARS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuotaRejection {
    WalletBalanceExhausted,
    VirtualKeyQuotaExceeded,
}

impl QuotaRejection {
    pub(crate) fn into_openai_error(self) -> OpenAiError {
        match self {
            Self::WalletBalanceExhausted => {
                OpenAiError::insufficient_quota("Insufficient wallet balance")
            }
            Self::VirtualKeyQuotaExceeded => {
                OpenAiError::insufficient_quota("Virtual key quota limit exceeded")
            }
        }
    }
}

pub(super) fn validate_key_name(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    let char_count = trimmed.chars().count();
    if char_count == 0 {
        return Err(ApiError::validation_failed("virtual key name is required")
            .with_field("name", "must not be empty"));
    }
    if char_count > MAX_KEY_NAME_CHARS {
        return Err(ApiError::validation_failed("virtual key name is too long")
            .with_field("name", "must be at most 64 characters"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(
            ApiError::validation_failed("virtual key name contains invalid characters")
                .with_field("name", "must not contain control characters"),
        );
    }
    Ok(trimmed.to_string())
}

pub(super) fn validate_rpm_limit(raw: i64) -> Result<u32, ApiError> {
    if !(MIN_RPM_LIMIT..=MAX_RPM_LIMIT).contains(&raw) {
        return Err(
            ApiError::validation_failed("rpmLimit must be between 1 and 10000")
                .with_field("rpmLimit", "must be between 1 and 10000"),
        );
    }
    u32::try_from(raw).map_err(|_| {
        ApiError::validation_failed("rpmLimit must be between 1 and 10000")
            .with_field("rpmLimit", "must be between 1 and 10000")
    })
}

pub(super) fn validate_quota_limit_nano_usd(raw: Option<i64>) -> Result<Option<i64>, ApiError> {
    match raw {
        None => Ok(None),
        Some(limit) if limit < 0 => Err(ApiError::validation_failed(
            "quotaLimitNanoUsd must be non-negative or null",
        )
        .with_field("quotaLimitNanoUsd", "must be greater than or equal to 0")),
        Some(limit) => Ok(Some(limit)),
    }
}

pub(super) fn validate_and_dedup_allowed_models(raw: &[String]) -> Result<Vec<String>, ApiError> {
    if raw.len() > MAX_ALLOWED_MODELS_COUNT {
        return Err(
            ApiError::validation_failed("too many entries in allowedModels")
                .with_field("allowedModels", "must contain at most 128 models"),
        );
    }

    let mut seen = HashSet::with_capacity(raw.len());
    let mut deduped = Vec::with_capacity(raw.len());

    for entry in raw {
        let trimmed = entry.trim();
        let len = trimmed.chars().count();
        if len == 0 {
            return Err(ApiError::validation_failed(
                "allowedModels must not contain blank model names",
            )
            .with_field("allowedModels", "model identifier must not be empty"));
        }
        if len > MAX_MODEL_ID_CHARS {
            return Err(ApiError::validation_failed(
                "model identifier in allowedModels is too long",
            )
            .with_field(
                "allowedModels",
                "model identifier must be at most 128 characters",
            ));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(ApiError::validation_failed(
                "model identifier in allowedModels contains control characters",
            )
            .with_field("allowedModels", "must not contain control characters"));
        }

        if seen.insert(trimmed.to_string()) {
            deduped.push(trimmed.to_string());
        }
    }

    Ok(deduped)
}

pub(super) fn validate_expires_at_ms(
    raw: Option<i64>,
    now_ms: i64,
) -> Result<Option<i64>, ApiError> {
    match raw {
        None => Ok(None),
        Some(ts) if ts <= 0 || ts <= now_ms => Err(ApiError::validation_failed(
            "expiresAtMs must be a future timestamp",
        )
        .with_field("expiresAtMs", "must be greater than current server time")),
        Some(ts) => Ok(Some(ts)),
    }
}

pub(crate) fn is_model_allowed(allowed_models: &[String], requested_model: &str) -> bool {
    let target = requested_model.trim();
    if target.is_empty() {
        return false;
    }
    if allowed_models.is_empty() {
        return true;
    }
    allowed_models.iter().any(|candidate| candidate == target)
}

pub(crate) fn check_two_tier_quota(
    user_balance_nano_usd: i64,
    key_quota_limit_nano_usd: Option<i64>,
    key_quota_used_nano_usd: i64,
) -> Result<(), QuotaRejection> {
    if user_balance_nano_usd <= 0 {
        return Err(QuotaRejection::WalletBalanceExhausted);
    }
    if let Some(limit) = key_quota_limit_nano_usd
        && key_quota_used_nano_usd >= limit
    {
        return Err(QuotaRejection::VirtualKeyQuotaExceeded);
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn validates_key_name_rpm_quota_and_expiration_boundaries() {
        assert_eq!(
            validate_key_name("  Production Backend Key  ").unwrap(),
            "Production Backend Key"
        );
        assert_eq!(
            validate_key_name("   ").unwrap_err().code,
            "VALIDATION_FAILED"
        );
        assert!(
            validate_key_name("bad\nname")
                .unwrap_err()
                .fields
                .contains_key("name")
        );
        assert!(
            validate_key_name(&"k".repeat(MAX_KEY_NAME_CHARS + 1))
                .unwrap_err()
                .fields
                .contains_key("name")
        );

        assert_eq!(validate_rpm_limit(1).unwrap(), 1);
        assert_eq!(validate_rpm_limit(10_000).unwrap(), 10_000);
        for bad_rpm in [-1, 0, 10_001] {
            let err = validate_rpm_limit(bad_rpm).unwrap_err();
            assert_eq!(err.code, "VALIDATION_FAILED");
            assert!(err.fields.contains_key("rpmLimit"));
        }

        assert_eq!(validate_quota_limit_nano_usd(None).unwrap(), None);
        assert_eq!(validate_quota_limit_nano_usd(Some(0)).unwrap(), Some(0));
        assert_eq!(
            validate_quota_limit_nano_usd(Some(5_000_000_000)).unwrap(),
            Some(5_000_000_000)
        );
        let neg_quota = validate_quota_limit_nano_usd(Some(-1)).unwrap_err();
        assert_eq!(neg_quota.code, "VALIDATION_FAILED");
        assert!(neg_quota.fields.contains_key("quotaLimitNanoUsd"));

        let now = 1_700_000_000_000_i64;
        assert_eq!(validate_expires_at_ms(None, now).unwrap(), None);
        assert_eq!(
            validate_expires_at_ms(Some(now + 60_000), now).unwrap(),
            Some(now + 60_000)
        );
        for bad_exp in [0, -100, now - 1, now] {
            let err = validate_expires_at_ms(Some(bad_exp), now).unwrap_err();
            assert_eq!(err.code, "VALIDATION_FAILED");
            assert!(err.fields.contains_key("expiresAtMs"));
        }
    }

    #[test]
    fn deduplicates_allowed_models_and_evaluates_exact_whitelist_matching() {
        let deduped = validate_and_dedup_allowed_models(&[
            "  gpt-4o ".to_string(),
            "claude-3-7-sonnet".to_string(),
            "gpt-4o".to_string(),
            "deepseek-r1".to_string(),
        ])
        .unwrap();
        assert_eq!(deduped, vec!["gpt-4o", "claude-3-7-sonnet", "deepseek-r1"]);

        assert_eq!(
            validate_and_dedup_allowed_models(&[] as &[String]).unwrap(),
            Vec::<String>::new()
        );

        let empty_entry_err =
            validate_and_dedup_allowed_models(&["gpt-4o".to_string(), "   ".to_string()])
                .unwrap_err();
        assert_eq!(empty_entry_err.code, "VALIDATION_FAILED");
        assert!(empty_entry_err.fields.contains_key("allowedModels"));

        // Empty whitelist allows all active models
        assert!(is_model_allowed(&[], "gpt-4o"));
        assert!(is_model_allowed(&[], "any-active-model"));
        assert!(!is_model_allowed(&[], ""));

        // Non-empty whitelist enforces exact match
        assert!(is_model_allowed(&deduped, "gpt-4o"));
        assert!(is_model_allowed(&deduped, "claude-3-7-sonnet"));
        assert!(!is_model_allowed(&deduped, "GPT-4O"));
        assert!(!is_model_allowed(&deduped, "gpt-4o-mini"));
    }

    #[test]
    fn evaluates_two_tier_wallet_and_subkey_quota_admission() {
        // Wallet <= 0 fails immediately regardless of key quota
        assert_eq!(
            check_two_tier_quota(0, None, 0).unwrap_err(),
            QuotaRejection::WalletBalanceExhausted
        );
        assert_eq!(
            check_two_tier_quota(-50, Some(10_000), 0).unwrap_err(),
            QuotaRejection::WalletBalanceExhausted
        );

        // Wallet > 0 and unlimited key quota succeeds
        assert!(check_two_tier_quota(1, None, 999_999_999).is_ok());

        // Wallet > 0 and key quota under cap succeeds
        assert!(check_two_tier_quota(1_000, Some(500), 499).is_ok());

        // Key quota reached or exceeded fails with VirtualKeyQuotaExceeded
        assert_eq!(
            check_two_tier_quota(1_000, Some(500), 500).unwrap_err(),
            QuotaRejection::VirtualKeyQuotaExceeded
        );
        assert_eq!(
            check_two_tier_quota(1_000, Some(500), 501).unwrap_err(),
            QuotaRejection::VirtualKeyQuotaExceeded
        );
        assert_eq!(
            check_two_tier_quota(1_000, Some(0), 0).unwrap_err(),
            QuotaRejection::VirtualKeyQuotaExceeded
        );
    }
}
