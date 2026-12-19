//! Minimal strict ISO-8601 UTC timestamp parsing for provider meter data.

/// Parses `YYYY-MM-DDTHH:MM:SS[.fraction]Z` into unix seconds.
///
/// The opencode-go `/v1/usage` meters report `resetsAt` in exactly this shape
/// (docs/specs/providers/01-opencode-go.md, "Quota meters").
pub(crate) fn parse_iso8601_z(input: &str) -> Option<u64> {
    let fields = parse_shape(input)?;
    unix_seconds(&fields)
}

/// The six numeric fields of one timestamp.
struct Fields {
    year: u64,
    month: u64,
    day: u64,
    hour: u64,
    minute: u64,
    second: u64,
}

/// Validates the fixed-position shape `YYYY-MM-DDTHH:MM:SS[.fraction]Z` and
/// extracts the numeric fields; anything off-shape rejects.
fn parse_shape(input: &str) -> Option<Fields> {
    let bytes = input.as_bytes();
    // Fixed-position slicing below requires single-byte characters;
    // non-ASCII input rejects before any slice can straddle a boundary.
    if bytes.len() < 20 || !input.is_ascii() {
        return None;
    }
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || bytes.get(10) != Some(&b'T')
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }
    let fields = Fields {
        year: digits(&input[0..4])?,
        month: digits(&input[5..7])?,
        day: digits(&input[8..10])?,
        hour: digits(&input[11..13])?,
        minute: digits(&input[14..16])?,
        second: digits(&input[17..19])?,
    };
    if !valid_suffix(&input[19..]) {
        return None;
    }
    Some(fields)
}

/// Validates the trailing `[.fraction]Z` suffix: an optional dot followed by
/// at least one fraction digit, then exactly `Z`.
fn valid_suffix(rest: &str) -> bool {
    let rest = match rest.strip_prefix('.') {
        Some(frac) => {
            let digits_len = frac.bytes().take_while(u8::is_ascii_digit).count();
            if digits_len == 0 {
                return false;
            }
            &frac[digits_len..]
        }
        None => rest,
    };
    rest == "Z"
}

/// The length in days of `month` (one-based) in `year`.
fn days_in_month(year: u64, month: u64) -> u64 {
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ][(month - 1) as usize]
}

/// Range-checks the fields and converts them to unix seconds via Howard
/// Hinnant's days-from-civil, shifted to the unix epoch.
///
/// Signed arithmetic throughout: year 0000 or underflow-shaped input must
/// reject as out-of-range below, never panic.
fn unix_seconds(fields: &Fields) -> Option<u64> {
    let Fields {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = *fields;
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    if day < 1 || day > days_in_month(year, month) {
        return None;
    }
    let y = year as i64 - i64::from(month <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    if days < 0 {
        return None;
    }
    Some(days as u64 * 86_400 + hour * 3600 + minute * 60 + second)
}

fn digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
