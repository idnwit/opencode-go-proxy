//! Dashboard and history period selection.
//!
//! `docs/specs/console/04-usage-views.md` rule 5: periods are `24h`, `7d`,
//! `30d`, and month-to-date; the selection persists in the URL.

use ocp_kernel_quota::QuotaPeriod;

/// Milliseconds per hour for window arithmetic.
const HOUR_MS: u64 = 3_600_000;
/// Milliseconds per day for window arithmetic.
const DAY_MS: u64 = 86_400_000;

/// A dashboard period selection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Period {
    /// Trailing 24 hours.
    Hours24,
    /// Trailing 7 days.
    Days7,
    /// Trailing 30 days.
    Days30,
    /// UTC calendar month to date; the default.
    MonthToDate,
}

impl Period {
    /// Parses the URL query value; unknown values fall back to the default.
    pub fn parse(value: Option<&str>) -> Self {
        match value {
            Some("24h") => Self::Hours24,
            Some("7d") => Self::Days7,
            Some("30d") => Self::Days30,
            _ => Self::MonthToDate,
        }
    }

    /// Returns the canonical URL value.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::MonthToDate => "MTD",
        }
    }

    /// Returns every period in display order.
    pub fn all() -> [Period; 4] {
        [Self::Hours24, Self::Days7, Self::Days30, Self::MonthToDate]
    }

    /// Returns the `[from_ms, to_ms)` window ending at `now_unix` seconds.
    pub fn window_ms(&self, now_unix: u64) -> (u64, u64) {
        let to_ms = now_unix.saturating_mul(1_000);
        match self {
            Self::Hours24 => (to_ms.saturating_sub(24 * HOUR_MS), to_ms),
            Self::Days7 => (to_ms.saturating_sub(7 * DAY_MS), to_ms),
            Self::Days30 => (to_ms.saturating_sub(30 * DAY_MS), to_ms),
            Self::MonthToDate => {
                let period = QuotaPeriod::containing(now_unix);
                (period.starts_at_unix() * 1_000, to_ms)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_defaults_to_month_to_date() {
        let cases = [
            (None, Period::MonthToDate),
            (Some("24h"), Period::Hours24),
            (Some("7d"), Period::Days7),
            (Some("30d"), Period::Days30),
            (Some("MTD"), Period::MonthToDate),
            (Some("garbage"), Period::MonthToDate),
        ];
        for (input, want) in cases {
            assert_eq!(Period::parse(input), want, "case={input:?}");
        }
    }

    #[test]
    fn trailing_windows_end_at_now() {
        let now = 1_700_000_000u64;
        let (from, to) = Period::Hours24.window_ms(now);
        assert_eq!(to - from, 24 * HOUR_MS);
        let (from, to) = Period::Days7.window_ms(now);
        assert_eq!(to - from, 7 * DAY_MS);
        let (from, to) = Period::Days30.window_ms(now);
        assert_eq!(to - from, 30 * DAY_MS);
    }

    #[test]
    fn month_to_date_starts_at_aligned_month_start() {
        // 2024-02-22T00:00:00Z = 1708560000
        let (from, _to) = Period::MonthToDate.window_ms(1_708_560_000);
        assert_eq!(from, 1_706_745_600_000, "2024-02-01T00:00:00Z in ms");
    }
}
