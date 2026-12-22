//! The UTC calendar day usage is bucketed by.

/// Milliseconds per UTC day for day-group bucketing.
const DAY_MS: u64 = 86_400_000;

/// Formats the UTC calendar date of a Unix millisecond timestamp as `YYYY-MM-DD`.
///
/// Uses Howard Hinnant's branch-free civil-from-days algorithm: the epoch
/// shifts to 0000-03-01 so leap days land at era ends, then era, year-of-era,
/// and month peel off arithmetically. `days` is bounded by `u64::MAX /
/// DAY_MS` (~2.1e11), so all intermediate values fit `i64` exactly.
pub fn utc_day_key(unix_ms: u64) -> String {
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
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::utc_day_key;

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
}
