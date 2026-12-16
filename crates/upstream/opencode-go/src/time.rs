//! Minimal strict ISO-8601 UTC timestamp parsing for provider meter data.

/// Parses `YYYY-MM-DDTHH:MM:SS[.fraction]Z` into unix seconds.
///
/// The opencode-go `/v1/usage` meters report `resetsAt` in exactly this shape
/// (docs/specs/providers/01-opencode-go.md, "Quota meters").
pub(crate) fn parse_iso8601_z(input: &str) -> Option<u64> {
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
    let year: u64 = digits(&input[0..4])?;
    let month: u64 = digits(&input[5..7])?;
    let day: u64 = digits(&input[8..10])?;
    let hour: u64 = digits(&input[11..13])?;
    let minute: u64 = digits(&input[14..16])?;
    let second: u64 = digits(&input[17..19])?;

    let rest = &input[19..];
    let rest = if let Some(frac) = rest.strip_prefix('.') {
        let digits_len = frac.bytes().take_while(u8::is_ascii_digit).count();
        if digits_len == 0 {
            return None;
        }
        &frac[digits_len..]
    } else {
        rest
    };
    if rest != "Z" {
        return None;
    }

    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days_in_month = [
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
    ];
    if day < 1 || day > days_in_month[(month - 1) as usize] {
        return None;
    }

    // Howard Hinnant's days-from-civil, shifted to the unix epoch.
    // Signed arithmetic throughout: year 0000 or underflow-shaped input must
    // reject as out-of-range below, never panic.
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
    let secs = days as u64 * 86_400 + hour * 3600 + minute * 60 + second;
    Some(secs)
}

fn digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
