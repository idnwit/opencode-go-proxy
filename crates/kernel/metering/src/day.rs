//! UTC calendar days: the bucket usage is summed and shown by.
//!
//! Howard Hinnant's civil-calendar algorithms, so no date crate is needed.

/// Milliseconds per UTC day.
const DAY_MS: u64 = 86_400_000;

/// Returns the UTC civil `(year, month, day)` of a Unix millisecond timestamp.
///
/// The epoch shifts to 0000-03-01 so leap days land at era ends, then era,
/// year-of-era, and month peel off arithmetically. `days` is bounded by
/// `u64::MAX / DAY_MS` (~2.1e11), so all intermediate values fit `i64` exactly.
pub fn utc_date(unix_ms: u64) -> (i64, i64, i64) {
    let days = i64::try_from(unix_ms / DAY_MS).unwrap_or(i64::MAX);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + 3 - 12 * (mp / 10);
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Formats the UTC calendar date of a Unix millisecond timestamp as `YYYY-MM-DD`.
pub fn utc_day_key(unix_ms: u64) -> String {
    let (year, month, day) = utc_date(unix_ms);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Parses a `YYYY-MM-DD` UTC day into Unix milliseconds at its midnight.
///
/// Returns `None` for malformed input and for days before the epoch.
pub fn parse_utc_day_ms(value: &str) -> Option<u64> {
    let mut parts = value.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let shifted = year.checked_sub(i64::from(month <= 2))?;
    let era = shifted.div_euclid(400);
    let yoe = shifted.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era.checked_mul(146_097)?.checked_add(doe - 719_468)?;
    u64::try_from(days).ok()?.checked_mul(DAY_MS)
}

#[cfg(test)]
mod tests {
    use super::{parse_utc_day_ms, utc_day_key};

    #[test]
    fn utc_day_key_formats_known_dates() {
        let cases = [
            (0u64, "1970-01-01"),
            (86_400_000, "1970-01-02"),
            (1_704_067_200_000, "2024-01-01"),
            (1_708_560_000_000, "2024-02-22"),
            (951_782_400_000, "2000-02-29"),
            (951_868_800_000, "2000-03-01"),
            (1_704_067_199_999, "2023-12-31"),
            (4_107_542_400_000, "2100-03-01"),
        ];
        for (ms, want) in cases {
            assert_eq!(utc_day_key(ms), want, "case ms={ms}");
        }
    }

    #[test]
    fn days_parse_back_to_midnight_or_reject() {
        for unix_ms in [0, 951_782_400_000, 1_708_560_000_000, 4_107_542_400_000] {
            let key = utc_day_key(unix_ms);
            assert_eq!(parse_utc_day_ms(&key), Some(unix_ms), "case={key}");
        }
        for bad in [
            "",
            "2024-02",
            "2024-13-01",
            "2024-00-01",
            "2024-01-32",
            "2024-02-22-extra",
            "not-a-date",
            "1969-12-31",
            "9223372036854775807-12-31",
        ] {
            assert_eq!(parse_utc_day_ms(bad), None, "case={bad}");
        }
    }
}
