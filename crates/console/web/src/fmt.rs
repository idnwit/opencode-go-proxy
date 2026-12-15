//! Number, cost, and time formatting shared by every page.
//!
//! Design-system rule 7: cost displays in dollars with small-value precision
//! under $1 and two decimals above; quota costs display as whole dollars.
//! Design-system rule 3: tabular numerals for every metric.

/// Formats token counts compactly: `1.24M`, `8.1k`, `342`.
pub fn tokens(value: u64) -> String {
    if value >= 1_000_000 {
        let millions = value as f64 / 1_000_000.0;
        let formatted = format!("{millions:.2}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}M")
    } else if value >= 1_000 {
        let thousands = value as f64 / 1_000.0;
        let formatted = format!("{thousands:.1}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}k")
    } else {
        format!("{value}")
    }
}

/// Formats a micro-USD amount as a dollar estimate.
pub fn cost(micro_usd: u64) -> String {
    let dollars = micro_usd as f64 / 1_000_000.0;
    if dollars >= 1.0 {
        format!("${dollars:.2}")
    } else {
        format!("${dollars:.4}")
    }
}

/// Formats milliseconds latency as seconds: `1.84s`.
pub fn latency(ms: u64) -> String {
    format!("{:.2}s", ms as f64 / 1_000.0)
}

/// Formats a unix-ms UTC timestamp as `HH:MM:SS`.
pub fn time_of_day(unix_ms: u64) -> String {
    let secs = unix_ms / 1_000 % 86_400;
    format!("{:02}:{:02}:{:02}", secs / 3_600, secs / 60 % 60, secs % 60)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Returns the UTC civil `(year, month, day)` for unix seconds.
pub(crate) fn civil(unix_secs: u64) -> (u64, u64, u64) {
    // Howard Hinnant's civil-from-days algorithm, same family as the kernel's.
    let days = (unix_secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as u64, month as u64, day as u64)
}

/// Formats a unix-seconds UTC date as `Mar 02`.
pub fn date(unix_secs: u64) -> String {
    let (_year, month, day) = civil(unix_secs);
    format!("{} {:02}", MONTHS[(month - 1) as usize], day)
}

/// Formats a unix-ms UTC timestamp as `Mar 02`.
pub fn date_ms(unix_ms: u64) -> String {
    date(unix_ms / 1_000)
}

/// Formats compact in/out token pairs: `8.1k/1.2k`.
pub fn in_out(input: Option<u64>, output: Option<u64>) -> String {
    format!(
        "{}/{}",
        tokens(input.unwrap_or(0)),
        tokens(output.unwrap_or(0))
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_formatting_matches_design_examples() {
        let cases = [
            (1_240_000u64, "1.24M"),
            (2_000_000, "2M"),
            (8_100, "8.1k"),
            (860, "860"),
            (490_000, "490k"),
        ];
        for (input, want) in cases {
            assert_eq!(tokens(input), want, "case={input}");
        }
    }

    #[test]
    fn cost_formatting_matches_design_rule() {
        assert_eq!(cost(12_100), "$0.0121", "case=under one dollar");
        assert_eq!(cost(4_100_000), "$4.10", "case=over one dollar");
        assert_eq!(cost(0), "$0.0000", "case=zero");
    }

    #[test]
    fn civil_dates() {
        assert_eq!(date(1_708_560_000), "Feb 22", "case=known 2024 date");
        assert_eq!(
            time_of_day(1_708_560_000_000 + 3_600_000 * 14 + 60_000 * 32 + 8_000),
            "14:32:08"
        );
    }
}
