//! Exact decimal arithmetic for price-list cost computation.
//!
//! Floating point never enters metering (`docs/specs/core/04-metering.md`):
//! prices are exact decimal lexemes, token counts are integers, and the
//! product is rendered as an exact decimal string. Internally a decimal is a
//! `u128` mantissa scaled by a power of ten, which covers every realistic
//! price and token count with wide margin.

/// One exact non-negative decimal number: `mantissa × 10^-scale`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Decimal {
    mantissa: u128,
    scale: u32,
}

impl Decimal {
    /// Parses an exact decimal lexeme like `0.006`, `1.20`, or `3`.
    ///
    /// Scientific notation is rejected: price lists are operator config and
    /// plain decimal notation is the only accepted form, keeping the grammar
    /// auditable.
    pub(crate) fn parse(lexeme: &str) -> Option<Self> {
        let trimmed = lexeme.trim();
        let (int_part, frac_part) = match trimmed.split_once('.') {
            Some((i, f)) => (i, f),
            None => (trimmed, ""),
        };
        if int_part.is_empty() && frac_part.is_empty() {
            return None;
        }
        if !int_part.bytes().all(|b| b.is_ascii_digit())
            || !frac_part.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        Self::from_parts(int_part, frac_part)
    }

    fn from_parts(int_part: &str, frac_part: &str) -> Option<Self> {
        let int_value: u128 = if int_part.is_empty() {
            0
        } else {
            int_part.parse().ok()?
        };
        let scale = frac_part.len() as u32;
        let frac_value: u128 = if frac_part.is_empty() {
            0
        } else {
            frac_part.parse().ok()?
        };
        let mut mantissa = int_value
            .checked_mul(10u128.checked_pow(scale)?)?
            .checked_add(frac_value)?;
        let mut scale = scale;
        // Normalize trailing zeros so equality is numeric, not representational.
        while scale > 0 && mantissa % 10 == 0 {
            mantissa /= 10;
            scale -= 1;
        }
        Some(Self { mantissa, scale })
    }

    /// Multiplies by a non-negative integer, exact.
    pub(crate) fn times_u64(self, factor: u64) -> Option<Self> {
        Some(Self {
            mantissa: self.mantissa.checked_mul(u128::from(factor))?,
            scale: self.scale,
        })
    }

    /// Adds another decimal, exact. Scales align by widening the smaller one.
    pub(crate) fn plus(self, other: Self) -> Option<Self> {
        let (a, b) = if self.scale >= other.scale {
            (self, other)
        } else {
            (other, self)
        };
        let diff = a.scale - b.scale;
        let widened = b.mantissa.checked_mul(10u128.checked_pow(diff)?)?;
        Some(Self {
            mantissa: a.mantissa.checked_add(widened)?,
            scale: a.scale,
        })
    }

    /// Divides by a positive power of ten, exact.
    pub(crate) fn div_pow10(self, pow: u32) -> Self {
        Self {
            mantissa: self.mantissa,
            scale: self.scale + pow,
        }
    }

    /// Renders the exact decimal lexeme, trailing zeros trimmed but at least
    /// one fractional digit never enforced — integers render bare, matching
    /// the lexeme style cost already uses.
    pub(crate) fn render(&self) -> String {
        if self.mantissa == 0 {
            return "0".to_owned();
        }
        let digits = self.mantissa.to_string();
        let scale = self.scale as usize;
        if scale == 0 {
            return digits;
        }
        let padded = if digits.len() <= scale {
            format!("{}{}", "0".repeat(scale + 1 - digits.len()), digits)
        } else {
            digits
        };
        let split = padded.len() - scale;
        let (int_part, frac_part) = padded.split_at(split);
        let frac_trimmed = frac_part.trim_end_matches('0');
        if frac_trimmed.is_empty() {
            int_part.to_owned()
        } else {
            format!("{int_part}.{frac_trimmed}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decimal;

    #[test]
    fn parse_and_render_round_trip() {
        for lexeme in ["0", "0.006", "1.20", "3", "0.3", "12.500"] {
            let parsed = Decimal::parse(lexeme).expect("parse");
            let rendered = parsed.render();
            let reparsed = Decimal::parse(&rendered).expect("reparse");
            assert_eq!(parsed, reparsed, "lexeme={lexeme} rendered={rendered}");
        }
    }

    #[test]
    fn cost_arithmetic_is_exact() {
        // 42 tokens at $0.30 per million: 42 × 0.3 / 1e6 = 0.0000126
        let price = Decimal::parse("0.3").unwrap();
        let cost = price.times_u64(42).unwrap().div_pow10(6);
        assert_eq!(cost.render(), "0.0000126");
    }

    #[test]
    fn addition_aligns_scales() {
        let sum = Decimal::parse("0.006")
            .unwrap()
            .plus(Decimal::parse("1.2").unwrap())
            .unwrap();
        assert_eq!(sum.render(), "1.206");
    }

    #[test]
    fn rejects_negative_and_scientific() {
        assert!(Decimal::parse("-0.5").is_none());
        assert!(Decimal::parse("1e-5").is_none());
        assert!(Decimal::parse("abc").is_none());
    }
}
