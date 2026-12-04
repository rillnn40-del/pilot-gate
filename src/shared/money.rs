//! Fixed-point nano-USD (`i64` / `i128`) ceiling arithmetic and fallback token estimation.
//! Invariant: ZERO floating-point (`f32` / `f64`) billing calculations.

use std::fmt;

pub const NANO_PER_USD: i64 = 1_000_000_000;
pub const TOKENS_PER_MILLION: i128 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoneyError {
    NegativePrice { price_nano_per_1m: i64 },
    Overflow,
}

impl fmt::Display for MoneyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NegativePrice { price_nano_per_1m } => {
                write!(
                    f,
                    "token price per 1M must be non-negative (got {price_nano_per_1m})"
                )
            }
            Self::Overflow => write!(f, "monetary calculation overflowed i64 nano-USD range"),
        }
    }
}

impl std::error::Error for MoneyError {}

pub fn ceil_token_cost_nano_usd(tokens: u64, price_nano_per_1m: i64) -> Result<i64, MoneyError> {
    if price_nano_per_1m < 0 {
        return Err(MoneyError::NegativePrice { price_nano_per_1m });
    }
    if tokens == 0 || price_nano_per_1m == 0 {
        return Ok(0);
    }

    let product = i128::from(tokens)
        .checked_mul(i128::from(price_nano_per_1m))
        .ok_or(MoneyError::Overflow)?;
    let quot = product / TOKENS_PER_MILLION;
    let rem = product % TOKENS_PER_MILLION;
    let ceil_cost = if rem > 0 {
        quot.checked_add(1).ok_or(MoneyError::Overflow)?
    } else {
        quot
    };

    i64::try_from(ceil_cost).map_err(|_| MoneyError::Overflow)
}

pub fn compute_usage_cost_nano_usd(
    prompt_tokens: u64,
    completion_tokens: u64,
    input_nano_per_1m: i64,
    output_nano_per_1m: i64,
) -> Result<i64, MoneyError> {
    let input_cost = ceil_token_cost_nano_usd(prompt_tokens, input_nano_per_1m)?;
    let output_cost = ceil_token_cost_nano_usd(completion_tokens, output_nano_per_1m)?;
    input_cost
        .checked_add(output_cost)
        .ok_or(MoneyError::Overflow)
}

pub fn compute_usage_cost_with_cache_nano_usd(
    prompt_tokens: u64,
    cached_tokens: u64,
    completion_tokens: u64,
    input_nano_per_1m: i64,
    cached_input_nano_per_1m: Option<i64>,
    output_nano_per_1m: i64,
) -> Result<i64, MoneyError> {
    if input_nano_per_1m < 0 {
        return Err(MoneyError::NegativePrice {
            price_nano_per_1m: input_nano_per_1m,
        });
    }
    if output_nano_per_1m < 0 {
        return Err(MoneyError::NegativePrice {
            price_nano_per_1m: output_nano_per_1m,
        });
    }
    if let Some(c_price) = cached_input_nano_per_1m
        && c_price < 0
    {
        return Err(MoneyError::NegativePrice {
            price_nano_per_1m: c_price,
        });
    }

    let effective_cached = cached_tokens.min(prompt_tokens);
    let uncached_prompt = prompt_tokens - effective_cached;
    let effective_cache_price = cached_input_nano_per_1m.unwrap_or(input_nano_per_1m);

    let uncached_num = i128::from(uncached_prompt)
        .checked_mul(i128::from(input_nano_per_1m))
        .ok_or(MoneyError::Overflow)?;
    let cached_num = i128::from(effective_cached)
        .checked_mul(i128::from(effective_cache_price))
        .ok_or(MoneyError::Overflow)?;
    let input_numerator = uncached_num
        .checked_add(cached_num)
        .ok_or(MoneyError::Overflow)?;

    let input_cost = if input_numerator == 0 {
        0_i64
    } else {
        let quot = input_numerator / TOKENS_PER_MILLION;
        let rem = input_numerator % TOKENS_PER_MILLION;
        let ceil_val = if rem > 0 {
            quot.checked_add(1).ok_or(MoneyError::Overflow)?
        } else {
            quot
        };
        i64::try_from(ceil_val).map_err(|_| MoneyError::Overflow)?
    };

    let output_cost = ceil_token_cost_nano_usd(completion_tokens, output_nano_per_1m)?;
    input_cost
        .checked_add(output_cost)
        .ok_or(MoneyError::Overflow)
}

pub fn estimate_tokens_from_bytes(text_bytes: usize) -> u64 {
    if text_bytes == 0 {
        return 0;
    }
    let bytes_u64 = u64::try_from(text_bytes).unwrap_or(u64::MAX);
    bytes_u64.div_ceil(4)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn ceil_token_cost_prevents_one_token_zero_fee_freeloading_and_handles_free_models() {
        assert_eq!(NANO_PER_USD, 1_000_000_000);

        // $0.15 / 1M tokens = 150_000_000 nano-USD per 1M -> 1 token = 150 nano-USD
        assert_eq!(ceil_token_cost_nano_usd(1, 150_000_000).unwrap(), 150);

        // Ultra-cheap paid model: 100 nano-USD per 1M -> 1 token MUST round up to 1 nano-USD
        assert_eq!(ceil_token_cost_nano_usd(1, 100).unwrap(), 1);
        assert_eq!(ceil_token_cost_nano_usd(1, 1).unwrap(), 1);
        assert_eq!(ceil_token_cost_nano_usd(1_000_000, 1).unwrap(), 1);
        assert_eq!(ceil_token_cost_nano_usd(1_000_001, 1).unwrap(), 2);

        // Sub-nano remainder rounds up cleanly
        // 3 tokens * 500_000 nano/1M = 1_500_000 / 1_000_000 = 1.5 -> ceil = 2 nano-USD
        assert_eq!(ceil_token_cost_nano_usd(3, 500_000).unwrap(), 2);

        // Zero tokens or free model (price = 0) -> strictly 0 nano-USD
        assert_eq!(ceil_token_cost_nano_usd(0, 150_000_000).unwrap(), 0);
        assert_eq!(ceil_token_cost_nano_usd(0, 0).unwrap(), 0);
        assert_eq!(ceil_token_cost_nano_usd(250_000, 0).unwrap(), 0);
    }

    #[test]
    fn ceil_token_cost_and_usage_cost_reject_negative_prices_and_overflow() {
        assert_eq!(
            ceil_token_cost_nano_usd(10, -1).unwrap_err(),
            MoneyError::NegativePrice {
                price_nano_per_1m: -1
            }
        );
        assert_eq!(
            ceil_token_cost_nano_usd(u64::MAX, i64::MAX).unwrap_err(),
            MoneyError::Overflow
        );

        // Input $2.50/1M (2_500_000_000), Output $10.00/1M (10_000_000_000)
        // 1_000 prompt tokens = 2_500_000 nano-USD; 500 completion tokens = 5_000_000 nano-USD
        assert_eq!(
            compute_usage_cost_nano_usd(1_000, 500, 2_500_000_000, 10_000_000_000).unwrap(),
            7_500_000
        );

        // 1 prompt + 1 completion on ultra-low paid model -> 1 + 1 = 2 nano-USD
        assert_eq!(compute_usage_cost_nano_usd(1, 1, 100, 100).unwrap(), 2);

        // Addition overflow across prompt + completion costs returns MoneyError::Overflow
        assert_eq!(
            compute_usage_cost_nano_usd(1_000_000, 1_000_000, i64::MAX, i64::MAX).unwrap_err(),
            MoneyError::Overflow
        );
    }

    #[test]
    fn estimate_tokens_from_bytes_uses_ceil_div_four_and_zero_for_empty() {
        assert_eq!(estimate_tokens_from_bytes(0), 0);
        assert_eq!(estimate_tokens_from_bytes(1), 1);
        assert_eq!(estimate_tokens_from_bytes(3), 1);
        assert_eq!(estimate_tokens_from_bytes(4), 1);
        assert_eq!(estimate_tokens_from_bytes(5), 2);
        assert_eq!(estimate_tokens_from_bytes(8), 2);
        assert_eq!(estimate_tokens_from_bytes(401), 101);
        assert!(estimate_tokens_from_bytes(usize::MAX) > 0);
    }

    #[test]
    fn cache_discounted_cost_prevents_double_charge_clamps_overflow_and_matches_base_when_absent() {
        // 1. Mathematical equivalence when cached_tokens == 0 or cached_input_nano_per_1m == None
        for (pt, ct, inp, outp) in [
            (0_u64, 0_u64, 150_000_000_i64, 600_000_000_i64),
            (1, 0, 100, 600_000_000),
            (1_000, 500, 2_500_000_000, 10_000_000_000),
            (3, 7, 500_000, 500_000),
        ] {
            let base = compute_usage_cost_nano_usd(pt, ct, inp, outp).unwrap();
            assert_eq!(
                compute_usage_cost_with_cache_nano_usd(pt, 0, ct, inp, Some(inp / 2), outp)
                    .unwrap(),
                base
            );
            assert_eq!(
                compute_usage_cost_with_cache_nano_usd(pt, pt / 2, ct, inp, None, outp).unwrap(),
                base
            );
        }

        // 2. Anti-double-charge: prompt_tokens=1_000 INCLUDES cached_tokens=800!
        //    uncached = 200 * $0.27/1M (270_000_000) = 54_000 nano-USD
        //    cached   = 800 * $0.07/1M ( 70_000_000) = 56_000 nano-USD
        //    output   = 100 * $1.10/1M (1_100_000_000) = 110_000 nano-USD
        //    total    = 220_000 nano-USD (NOT 1_000*270 + 800*70!)
        assert_eq!(
            compute_usage_cost_with_cache_nano_usd(
                1_000,
                800,
                100,
                270_000_000,
                Some(70_000_000),
                1_100_000_000,
            )
            .unwrap(),
            220_000
        );

        // 3. Clamping when upstream reports cached_tokens > prompt_tokens: never underflows!
        assert_eq!(
            compute_usage_cost_with_cache_nano_usd(
                100,
                250,
                0,
                270_000_000,
                Some(70_000_000),
                1_100_000_000,
            )
            .unwrap(),
            7_000
        );

        // 4. Rejects negative cached price
        assert_eq!(
            compute_usage_cost_with_cache_nano_usd(10, 5, 0, 100, Some(-1), 100).unwrap_err(),
            MoneyError::NegativePrice {
                price_nano_per_1m: -1
            }
        );
    }
}
