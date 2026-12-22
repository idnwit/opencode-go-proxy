//! Pure quota-policy formatting for team and member pages.

use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};

use crate::fmt;
use crate::pages::dashboard::dimension_label;

/// Formats the exact dollar value for a prefilled policy input without `$`:
/// integer arithmetic down to one micro-USD, trailing zeros trimmed.
pub(crate) fn cost_cap_input(policy: &QuotaPolicy) -> String {
    match policy.get(&Dimension::CostTotal) {
        Some(QuotaBound::Finite(micro)) => {
            let text = format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000);
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        }
        _ => String::new(),
    }
}

/// Parses a plain dollar decimal with at most six fraction digits into exact
/// micro-USD; `None` for any other notation.
pub(crate) fn exact_micro_usd(dollars: &str) -> Option<u64> {
    let (whole, fraction) = dollars.split_once('.').unwrap_or((dollars, ""));
    let digits = |text: &str| text.bytes().all(|byte| byte.is_ascii_digit());
    if fraction.len() > 6 || !digits(whole) || !digits(fraction) {
        return None;
    }
    format!("{whole}{fraction:0<6}").parse().ok()
}

pub(super) fn allocation_summary(policy: &QuotaPolicy) -> String {
    let parts: Vec<String> = policy
        .iter()
        .map(|(dimension, bound)| {
            format!("{} {}", dimension_label(dimension), fmt::quota_bound(bound))
        })
        .collect();
    if parts.is_empty() {
        "no allocation".to_owned()
    } else {
        parts.join(" · ")
    }
}

pub(super) fn burn_percent(used: u64, limit: u64) -> u8 {
    if limit == 0 {
        100
    } else {
        used.saturating_mul(100)
            .checked_div(limit)
            .map_or(100, |value| u8::try_from(value.min(100)).unwrap_or(100))
    }
}

pub(super) fn finite(policy: &QuotaPolicy, dimension: &Dimension) -> Option<u64> {
    match policy.get(dimension) {
        Some(QuotaBound::Finite(amount)) => Some(amount),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handlers_teams::policy_from_field;

    #[test]
    fn cost_cap_prefill_round_trips_micro_usd_exactly() {
        let cases = [
            (0, "0"),
            (1, "0.000001"),
            (4_000, "0.004"),
            (12_340_000, "12.34"),
            (50_000_000, "50"),
            (100_500_000, "100.5"),
            (1_234_567, "1.234567"),
            // Beyond f64 integer precision: 2^53 micro-USD plus one.
            (9_007_199_254_740_993, "9007199254.740993"),
        ];
        for (micro, want) in cases {
            let policy = QuotaPolicy::from_dimensions(std::collections::BTreeMap::from([(
                Dimension::CostTotal,
                QuotaBound::Finite(micro),
            )]));
            let text = cost_cap_input(&policy);
            assert_eq!(text, want, "case=prefill {micro}");
            let parsed = policy_from_field(Some(&text)).expect("prefill accepted");
            assert_eq!(
                finite(&parsed, &Dimension::CostTotal),
                Some(micro),
                "case=round trip {micro}"
            );
        }
    }

    #[test]
    fn cost_cap_keeps_previously_accepted_notations() {
        let cases = [
            ("1e2", Some(100_000_000)),
            (".5", Some(500_000)),
            ("5.", Some(5_000_000)),
            ("+5", Some(5_000_000)),
            ("0.0000004", Some(0)),
            ("0.0000016", Some(2)),
            ("-1", None),
            ("NaN", None),
            ("1,5", None),
            (".", None),
            ("18446744074", None),
        ];
        for (input, want) in cases {
            let got = policy_from_field(Some(input))
                .ok()
                .and_then(|policy| finite(&policy, &Dimension::CostTotal));
            assert_eq!(got, want, "case={input}");
        }
    }
}
