//! Minimal UTC date parsing for usage query boundaries.
//!
//! `docs/specs/core/05-admin-api.md` usage queries carry `<date>` parameters.
//! Only the exact `YYYY-MM-DD` shape is accepted; anything else fails closed
//! as invalid input. The civil-calendar arithmetic mirrors the kernel quota
//! month logic so no date crate enters the dependency tree.

const SECONDS_PER_DAY: u64 = 86_400;

/// Days since the unix epoch for the civil date `(year, month, day)`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp_shift = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp_shift + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Returns whether a Gregorian year is a leap year.
fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in one Gregorian month, 1-based.
fn month_len(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap_year(year) => 29,
        _ => 28,
    }
}

/// Parses an exact `YYYY-MM-DD` UTC date into unix milliseconds at midnight.
///
/// Returns `None` for malformed shapes and impossible dates such as
/// `2024-02-30`; the wire layer maps `None` to a 400 validation failure.
pub fn parse_utc_date_ms(value: &str) -> Option<u64> {
    let mut parts = value.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || value.len() != 10 {
        return None;
    }
    if !(1..=12).contains(&month) || day < 1 || day > month_len(year, month) {
        return None;
    }
    let days = days_from_civil(year, month, day);
    if days < 0 {
        return None;
    }
    Some(days as u64 * SECONDS_PER_DAY * 1_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_known_dates() {
        let cases = [
            ("1970-01-01", 0u64),
            ("1970-01-02", 86_400_000),
            ("2024-01-01", 1_704_067_200_000),
            ("2000-02-29", 951_782_400_000),
        ];
        for (input, want) in cases {
            assert_eq!(parse_utc_date_ms(input), Some(want), "case={input}");
        }
    }

    #[test]
    fn rejects_malformed_dates() {
        let cases = [
            "2024-02-30",
            "2024-13-01",
            "2024-00-10",
            "2024-01-00",
            "2024-1-1",
            "2024/01/01",
            "junk",
            "2024-01-01-extra",
            "",
        ];
        for input in cases {
            assert_eq!(parse_utc_date_ms(input), None, "case={input}");
        }
    }
}
