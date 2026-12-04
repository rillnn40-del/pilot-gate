use rand::Rng as _;
use serde::{Deserialize, Serialize};

use crate::shared::error::ApiError;

const REDEMPTION_ALPHABET: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const MAX_REDEMPTION_CODE_LEN: usize = 64;
const MIN_BATCH_COUNT: i64 = 1;
const MAX_BATCH_COUNT: i64 = 50;
const MAX_TAG_OR_NOTE_CHARS: usize = 120;
const MAX_ADJUST_NOTE_CHARS: usize = 240;
const MS_PER_DAY: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum LedgerKind {
    Redeem,
    AdminAdjust,
    UsageCharge,
}

impl LedgerKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Redeem => "redeem",
            Self::AdminAdjust => "admin_adjust",
            Self::UsageCharge => "usage_charge",
        }
    }

    pub(super) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "redeem" => Some(Self::Redeem),
            "admin_adjust" => Some(Self::AdminAdjust),
            "usage_charge" => Some(Self::UsageCharge),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ValidatedCreateRedemptions {
    pub count: usize,
    pub amount_nano_usd: i64,
    pub batch_tag: String,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ValidatedCreateInvites {
    pub count: usize,
    pub note: String,
    pub expires_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ValidatedBalanceAdjustment {
    pub delta_nano_usd: i64,
    pub note: String,
}

pub(super) fn normalize_redemption_code(raw: &str) -> Result<String, ApiError> {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect();

    if cleaned.is_empty()
        || cleaned.len() > MAX_REDEMPTION_CODE_LEN
        || !cleaned
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(ApiError::code_invalid("redemption code is invalid")
            .with_field("code", "redemption code is invalid"));
    }

    Ok(cleaned)
}

pub(super) fn generate_redemption_code() -> String {
    let mut rand_bytes = [0_u8; 8];
    rand::rng().fill(&mut rand_bytes);

    let mut out = String::with_capacity(13);
    out.push_str("RDM-");
    for (idx, byte) in rand_bytes.iter().enumerate() {
        if idx == 4 {
            out.push('-');
        }
        let ch = REDEMPTION_ALPHABET[usize::from(byte & 0x1f)] as char;
        out.push(ch);
    }
    out
}

fn validate_issue_count(count: i64) -> Result<usize, ApiError> {
    if !(MIN_BATCH_COUNT..=MAX_BATCH_COUNT).contains(&count) {
        return Err(
            ApiError::validation_failed("count must be between 1 and 50")
                .with_field("count", "must be between 1 and 50"),
        );
    }
    usize::try_from(count).map_err(|_| {
        ApiError::validation_failed("count must be between 1 and 50")
            .with_field("count", "must be between 1 and 50")
    })
}

fn resolve_expires_at_ms(
    expires_in_days: Option<i64>,
    now_ms: i64,
) -> Result<Option<i64>, ApiError> {
    let Some(days) = expires_in_days else {
        return Ok(None);
    };

    if days <= 0 {
        return Err(
            ApiError::validation_failed("expiresInDays must be greater than 0")
                .with_field("expiresInDays", "must be greater than 0"),
        );
    }

    let ttl_ms = days.checked_mul(MS_PER_DAY).ok_or_else(|| {
        ApiError::validation_failed("expiresInDays is too large")
            .with_field("expiresInDays", "expiration timestamp overflow")
    })?;

    let expires_at_ms = now_ms.checked_add(ttl_ms).ok_or_else(|| {
        ApiError::validation_failed("expiresInDays is too large")
            .with_field("expiresInDays", "expiration timestamp overflow")
    })?;

    Ok(Some(expires_at_ms))
}

pub(super) fn validate_create_redemptions(
    count: i64,
    amount_nano_usd: i64,
    batch_tag: Option<&str>,
    expires_in_days: Option<i64>,
    now_ms: i64,
) -> Result<ValidatedCreateRedemptions, ApiError> {
    let count_usize = validate_issue_count(count)?;

    if amount_nano_usd <= 0 {
        return Err(
            ApiError::validation_failed("amountNanoUsd must be greater than 0")
                .with_field("amountNanoUsd", "must be greater than 0"),
        );
    }

    let trimmed_tag = batch_tag.unwrap_or("").trim();
    if trimmed_tag.chars().count() > MAX_TAG_OR_NOTE_CHARS {
        return Err(
            ApiError::validation_failed("batchTag must be at most 120 characters")
                .with_field("batchTag", "must be at most 120 characters"),
        );
    }

    let expires_at_ms = resolve_expires_at_ms(expires_in_days, now_ms)?;

    Ok(ValidatedCreateRedemptions {
        count: count_usize,
        amount_nano_usd,
        batch_tag: trimmed_tag.to_string(),
        expires_at_ms,
    })
}

pub(super) fn validate_create_invites(
    count: i64,
    note: Option<&str>,
    expires_in_days: Option<i64>,
    now_ms: i64,
) -> Result<ValidatedCreateInvites, ApiError> {
    let count_usize = validate_issue_count(count)?;

    let trimmed_note = note.unwrap_or("").trim();
    if trimmed_note.chars().count() > MAX_TAG_OR_NOTE_CHARS {
        return Err(
            ApiError::validation_failed("note must be at most 120 characters")
                .with_field("note", "must be at most 120 characters"),
        );
    }

    let expires_at_ms = resolve_expires_at_ms(expires_in_days, now_ms)?;

    Ok(ValidatedCreateInvites {
        count: count_usize,
        note: trimmed_note.to_string(),
        expires_at_ms,
    })
}

pub(super) fn validate_balance_adjustment(
    delta_nano_usd: i64,
    note: &str,
) -> Result<ValidatedBalanceAdjustment, ApiError> {
    if delta_nano_usd == 0 {
        return Err(ApiError::validation_failed("deltaNanoUsd must not be zero")
            .with_field("deltaNanoUsd", "must not be zero"));
    }

    let trimmed_note = note.trim();
    let note_len = trimmed_note.chars().count();
    if note_len == 0 {
        return Err(
            ApiError::validation_failed("note is required for balance adjustment")
                .with_field("note", "must not be empty"),
        );
    }
    if note_len > MAX_ADJUST_NOTE_CHARS {
        return Err(
            ApiError::validation_failed("note must be at most 240 characters")
                .with_field("note", "must be at most 240 characters"),
        );
    }

    Ok(ValidatedBalanceAdjustment {
        delta_nano_usd,
        note: trimmed_note.to_string(),
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_redemption_code_and_rejects_empty_or_malformed() {
        assert_eq!(
            normalize_redemption_code("  rdm-ab23 - cd45 \n").unwrap(),
            "RDM-AB23-CD45"
        );
        assert_eq!(
            normalize_redemption_code("pilot_gift_2026").unwrap(),
            "PILOT_GIFT_2026"
        );

        let too_long = "R".repeat(65);
        for invalid in [
            "",
            "   \t\n ",
            "RDM-BAD!@#",
            "RDM-中文-1234",
            too_long.as_str(),
        ] {
            let err = normalize_redemption_code(invalid).unwrap_err();
            assert_eq!(
                err.code, "CODE_INVALID",
                "expected CODE_INVALID for '{invalid}'"
            );
        }
    }

    #[test]
    fn generates_unique_rdm_xxxx_xxxx_codes_from_unambiguous_alphabet() {
        let mut seen = std::collections::HashSet::new();
        for _ in 0..64 {
            let code = generate_redemption_code();
            assert_eq!(code.len(), 13);
            assert!(code.starts_with("RDM-"));
            assert_eq!(&code[8..9], "-");
            for ch in code[4..8].chars().chain(code[9..13].chars()) {
                assert!(
                    ch.is_ascii_uppercase() || ch.is_ascii_digit(),
                    "unexpected char '{ch}' in {code}"
                );
                assert!(
                    !matches!(ch, '0' | 'O' | '1' | 'I'),
                    "ambiguous character '{ch}' found in {code}"
                );
            }
            assert!(seen.insert(code));
        }
    }

    #[test]
    fn validates_batch_issuance_counts_amounts_tags_and_expiration_overflow() {
        let now = 1_764_842_400_000_i64;

        let ok_rdm =
            validate_create_redemptions(5, 10_000_000_000, Some("  launch-2026  "), Some(30), now)
                .unwrap();
        assert_eq!(ok_rdm.count, 5);
        assert_eq!(ok_rdm.amount_nano_usd, 10_000_000_000);
        assert_eq!(ok_rdm.batch_tag, "launch-2026");
        assert_eq!(ok_rdm.expires_at_ms, Some(now + 30 * 86_400_000));

        let no_exp = validate_create_redemptions(1, 1, None, None, now).unwrap();
        assert_eq!(no_exp.batch_tag, "");
        assert_eq!(no_exp.expires_at_ms, None);

        // Invalid counts
        for bad_count in [0, -5, 51, 999] {
            let err = validate_create_redemptions(bad_count, 100, None, None, now).unwrap_err();
            assert_eq!(err.code, "VALIDATION_FAILED");
            assert!(err.fields.contains_key("count"));

            let inv_err = validate_create_invites(bad_count, None, None, now).unwrap_err();
            assert_eq!(inv_err.code, "VALIDATION_FAILED");
            assert!(inv_err.fields.contains_key("count"));
        }

        // Invalid amounts
        for bad_amount in [0, -1, i64::MIN] {
            let err = validate_create_redemptions(1, bad_amount, None, None, now).unwrap_err();
            assert_eq!(err.code, "VALIDATION_FAILED");
            assert!(err.fields.contains_key("amountNanoUsd"));
        }

        // Invalid expiresInDays (zero, negative, multiplication overflow, addition overflow)
        for bad_days in [0, -1, -365, i64::MAX, i64::MAX / 1000] {
            let err = validate_create_redemptions(1, 100, None, Some(bad_days), now).unwrap_err();
            assert_eq!(err.code, "VALIDATION_FAILED");
            assert!(err.fields.contains_key("expiresInDays"));

            let inv_err = validate_create_invites(1, None, Some(bad_days), now).unwrap_err();
            assert_eq!(inv_err.code, "VALIDATION_FAILED");
            assert!(inv_err.fields.contains_key("expiresInDays"));
        }

        // Addition overflow with extreme `now`
        let near_max_err =
            validate_create_redemptions(1, 100, None, Some(2), i64::MAX - 10).unwrap_err();
        assert_eq!(near_max_err.code, "VALIDATION_FAILED");
        assert!(near_max_err.fields.contains_key("expiresInDays"));

        // Overlong batchTag
        let long_tag = "x".repeat(121);
        let tag_err = validate_create_redemptions(1, 100, Some(&long_tag), None, now).unwrap_err();
        assert_eq!(tag_err.code, "VALIDATION_FAILED");
        assert!(tag_err.fields.contains_key("batchTag"));
    }

    #[test]
    fn validates_manual_balance_adjustment_parameters() {
        let credit = validate_balance_adjustment(5_000_000_000, "  SLA credit  ").unwrap();
        assert_eq!(credit.delta_nano_usd, 5_000_000_000);
        assert_eq!(credit.note, "SLA credit");

        let debit = validate_balance_adjustment(-2_500_000_000, "Chargeback reversal").unwrap();
        assert_eq!(debit.delta_nano_usd, -2_500_000_000);
        assert_eq!(debit.note, "Chargeback reversal");

        let zero_err = validate_balance_adjustment(0, "valid note").unwrap_err();
        assert_eq!(zero_err.code, "VALIDATION_FAILED");
        assert!(zero_err.fields.contains_key("deltaNanoUsd"));

        let empty_note_err = validate_balance_adjustment(100, "   \t ").unwrap_err();
        assert_eq!(empty_note_err.code, "VALIDATION_FAILED");
        assert!(empty_note_err.fields.contains_key("note"));

        let long_note = "n".repeat(241);
        let long_note_err = validate_balance_adjustment(100, &long_note).unwrap_err();
        assert_eq!(long_note_err.code, "VALIDATION_FAILED");
        assert!(long_note_err.fields.contains_key("note"));
    }
}
