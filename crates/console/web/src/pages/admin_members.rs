//! Admin members list and member drill-down pages, copying `admin-members.html`
//! and `admin-member-detail.html`.

mod detail;
mod list;

pub(crate) use detail::{MemberDetailState, render_detail};
pub(crate) use list::render_list;

use ocp_kernel_quota::QuotaBound;

use crate::fmt;

/// Compact policy format: `500k total · $50 cost · 2 model caps`.
pub(crate) fn compact_policy(policy: &ocp_kernel_quota::QuotaPolicy) -> String {
    use ocp_kernel_quota::Dimension;
    let mut parts = Vec::new();
    let mut model_caps = 0usize;
    for (dimension, bound) in policy.iter() {
        let format_amount = |micro_cost: bool, amount: &QuotaBound| match amount {
            QuotaBound::Finite(amount) if micro_cost => fmt::quota_cost(*amount),
            QuotaBound::Finite(amount) => fmt::tokens(*amount),
            QuotaBound::Unlimited => "unlimited".to_owned(),
        };
        match dimension {
            Dimension::TokensTotal => parts.push(format!("{} total", format_amount(false, bound))),
            Dimension::CostTotal => parts.push(format!("{} cost", format_amount(true, bound))),
            Dimension::TokensModel(_) | Dimension::CostModel(_) => model_caps += 1,
        }
    }
    if model_caps > 0 {
        parts.push(format!("{model_caps} model caps"));
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" · ")
    }
}
