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

/// Formats a quota cost cap or quota-relative cost in whole dollars.
///
/// `docs/specs/console/05-teams.md` and design rule 7: quota costs are whole
/// dollars (`$50`), while metered estimates keep small-value precision.
pub fn quota_cost(micro_usd: u64) -> String {
    let dollars = (micro_usd as f64 / 1_000_000.0).round();
    format!("${dollars:.0}")
}

/// Formats one quota dimension amount in its own unit: cost dimensions in
/// whole dollars, token dimensions in compact tokens.
pub fn quota_bound(
    dimension: &ocp_kernel_quota::Dimension,
    bound: &ocp_kernel_quota::QuotaBound,
) -> String {
    use ocp_kernel_quota::{Dimension, QuotaBound};
    match bound {
        QuotaBound::Unlimited => "unlimited".to_owned(),
        QuotaBound::Finite(amount) => match dimension {
            Dimension::CostTotal | Dimension::CostModel(_) => quota_cost(*amount),
            Dimension::TokensTotal | Dimension::TokensModel(_) => tokens(*amount),
        },
    }
}

/// Formats milliseconds latency as seconds: `1.84s`.
pub fn latency(ms: u64) -> String {
    format!("{:.2}s", ms as f64 / 1_000.0)
}

/// Formats time-to-first-token milliseconds compactly: `120ms` or `1.84s`.
pub fn ttft(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else {
        latency(ms)
    }
}

/// Formats generation speed as `42.5 tok/s`.
pub fn tps(value: f64) -> String {
    format!("{value:.1} tok/s")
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

/// Parses a `YYYY-MM-DD` date input value into unix ms at UTC midnight.
///
/// Returns `None` for malformed input; the requests filter treats
/// unparseable dates as absent rather than erroring, because filter state
/// is user-editable URL text.
pub(crate) fn parse_date_ms(value: &str) -> Option<u64> {
    let mut parts = value.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Howard Hinnant's days-from-civil, the inverse of [`civil`].
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let yoe = shifted - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok()?.checked_mul(86_400_000)
}

/// Formats a unix-ms UTC timestamp as the `YYYY-MM-DD` value a date input
/// round-trips.
pub(crate) fn date_input_value(unix_ms: u64) -> String {
    let (year, month, day) = civil(unix_ms / 1_000);
    format!("{year:04}-{month:02}-{day:02}")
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
    fn quota_cost_formats_whole_dollars_and_dimensions_use_their_units() {
        use ocp_kernel_quota::{Dimension, ModelId, QuotaBound};
        assert_eq!(quota_cost(50_000_000), "$50", "case=fifty dollars");
        assert_eq!(quota_cost(12_600_000), "$13", "case=rounded dollars");
        let model = ModelId::new("kimi-k3").expect("model id");
        assert_eq!(
            quota_bound(&Dimension::TokensTotal, &QuotaBound::Finite(2_000_000)),
            "2M",
            "case=tokens bound"
        );
        assert_eq!(
            quota_bound(&Dimension::CostTotal, &QuotaBound::Finite(50_000_000)),
            "$50",
            "case=cost cap formatted as dollars"
        );
        assert_eq!(
            quota_bound(&Dimension::CostModel(model), &QuotaBound::Finite(5_000_000)),
            "$5",
            "case=model cost cap formatted as dollars"
        );
        assert_eq!(
            quota_bound(&Dimension::TokensTotal, &QuotaBound::Unlimited),
            "unlimited",
            "case=unlimited"
        );
    }

    #[test]
    fn date_input_roundtrip() {
        let ms = parse_date_ms("2024-02-22").expect("valid date");
        assert_eq!(date_input_value(ms), "2024-02-22", "case=roundtrip");
        assert_eq!(ms, 1_708_560_000_000, "case=utc midnight");
        let cases = [
            "",
            "2024-13-01",
            "2024-02-32",
            "not-a-date",
            "2024-02",
            "2024-02-22-extra",
        ];
        for case in cases {
            assert_eq!(parse_date_ms(case), None, "case={case}");
        }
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
