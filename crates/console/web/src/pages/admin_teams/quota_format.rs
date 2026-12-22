//! Pure quota-policy formatting for team and member pages.

use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};

use crate::fmt;
use crate::pages::dashboard::dimension_label;

/// Formats the raw dollar value for a prefilled policy input without `$`.
pub(crate) fn cost_cap_input(policy: &QuotaPolicy) -> String {
    match policy.get(&Dimension::CostTotal) {
        Some(QuotaBound::Finite(micro)) => {
            if micro % 1_000_000 == 0 {
                format!("{}", micro / 1_000_000)
            } else {
                let text = format!("{:.2}", micro as f64 / 1_000_000.0);
                let trimmed = text.trim_end_matches('0').trim_end_matches('.');
                trimmed.to_owned()
            }
        }
        _ => String::new(),
    }
}

/// Formats the raw token count for a prefilled policy input.
pub(crate) fn tokens_cap_input(policy: &QuotaPolicy) -> String {
    match policy.get(&Dimension::TokensTotal) {
        Some(QuotaBound::Finite(amount)) => amount.to_string(),
        _ => String::new(),
    }
}

pub(super) fn allocation_summary(policy: &QuotaPolicy) -> String {
    let parts: Vec<String> = policy
        .iter()
        .map(|(dimension, bound)| {
            format!(
                "{} {}",
                dimension_label(dimension),
                fmt::quota_bound(dimension, bound)
            )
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
