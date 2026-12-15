//! UTC calendar-month arithmetic.
//!
//! Implements Howard Hinnant's civil-calendar algorithms so the quota period
//! logic needs no date crate. All inputs are unix timestamps in seconds; the
//! kernel never reads a wall clock — callers inject `now`.

const SECONDS_PER_DAY: u64 = 86_400;

/// Returns days since the unix epoch for the civil date `(year, month, day)`.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = (if y >= 0 { y } else { y - 399 }) / 400;
    let yoe = y - era * 400;
    let mp_shift = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp_shift + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Returns the civil date `(year, month, day)` for days since the unix epoch.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = (if z >= 0 { z } else { z - 146_096 }) / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { y + 1 } else { y }, month, day)
}

/// Returns the unix timestamp of the first instant of the UTC month `(year, month)`.
fn month_start_unix(year: i64, month: i64) -> u64 {
    (days_from_civil(year, month, 1) * SECONDS_PER_DAY as i64) as u64
}

/// Returns the month after `(year, month)` as a `(year, month)` pair.
fn next_month(year: i64, month: i64) -> (i64, i64) {
    if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

/// Returns `(month_start, next_month_start)` unix timestamps for the UTC
/// calendar month containing `unix`.
pub fn containing_month(unix: u64) -> (u64, u64) {
    let days = (unix / SECONDS_PER_DAY) as i64;
    let (year, month, _day) = civil_from_days(days);
    let start = month_start_unix(year, month);
    let (ny, nm) = next_month(year, month);
    (start, month_start_unix(ny, nm))
}

/// Returns `(start, reset)` when `[start, reset)` spans exactly one aligned
/// UTC calendar month, `None` otherwise.
pub fn aligned_month(starts_at_unix: u64, resets_at_unix: u64) -> Option<(u64, u64)> {
    if starts_at_unix >= resets_at_unix || !starts_at_unix.is_multiple_of(SECONDS_PER_DAY) {
        return None;
    }
    let days = (starts_at_unix / SECONDS_PER_DAY) as i64;
    let (year, month, day) = civil_from_days(days);
    if day != 1 {
        return None;
    }
    let (ny, nm) = next_month(year, month);
    if month_start_unix(ny, nm) == resets_at_unix {
        Some((starts_at_unix, resets_at_unix))
    } else {
        None
    }
}
