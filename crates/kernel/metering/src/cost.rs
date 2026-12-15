use ocp_pipeline_core::ObservedCost;

use crate::{MeteringError, MicroUsd};

/// Micro-USD units per dollar; spec: `docs/specs/core/04-metering.md` cost normalization.
const MICROS_PER_DOLLAR: u64 = 1_000_000;

/// Exact decimal digits carried at micro-USD precision.
const MICRO_DECIMAL_DIGITS: usize = 6;

/// Normalizes the exact upstream decimal cost representation to integer micro-USD.
///
/// The decimal lexeme is parsed digit by digit; floating point never enters the
/// normalization path. Digits beyond micro-USD precision round half-up. Negative,
/// malformed, and overflowing lexemes are rejected.
pub fn normalize_cost(cost: &ObservedCost) -> Result<MicroUsd, MeteringError> {
    let lexeme = cost.as_decimal_lexeme();
    let (int_part, frac_part) = lexeme.split_once('.').map_or((lexeme, ""), |(i, f)| (i, f));
    if int_part.is_empty() && frac_part.is_empty() {
        return Err(MeteringError::InvalidCost);
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit())
        || !frac_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(MeteringError::InvalidCost);
    }

    let mut dollars: u64 = 0;
    for digit in int_part.bytes() {
        dollars = dollars
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(digit - b'0')))
            .ok_or(MeteringError::InvalidCost)?;
    }
    let mut micros = dollars
        .checked_mul(MICROS_PER_DOLLAR)
        .ok_or(MeteringError::InvalidCost)?;

    let mut frac_micros: u64 = 0;
    let mut digits = frac_part.bytes();
    for _ in 0..MICRO_DECIMAL_DIGITS {
        frac_micros = frac_micros * 10 + digits.next().map_or(0, |b| u64::from(b - b'0'));
    }
    if digits.next().is_some_and(|b| b >= b'5') {
        frac_micros += 1;
    }
    micros = micros
        .checked_add(frac_micros)
        .ok_or(MeteringError::InvalidCost)?;

    Ok(MicroUsd::new(micros))
}
