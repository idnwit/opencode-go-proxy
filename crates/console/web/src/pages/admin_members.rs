//! Admin members list and member drill-down pages, copying `admin-members.html`
//! and `admin-member-detail.html`.

mod detail;
mod list;

pub(crate) use detail::{MemberDetailState, render_detail};
pub(crate) use list::render_list;

use crate::fmt;

/// Compact policy format: `$50 cost · 2 model caps`.
pub(crate) fn compact_policy(policy: &ocp_kernel_quota::QuotaPolicy) -> String {
    use ocp_kernel_quota::Dimension;
    let mut parts = Vec::new();
    let mut model_caps = 0usize;
    for (dimension, bound) in policy.iter() {
        match dimension {
            Dimension::CostTotal => parts.push(format!("{} cost", fmt::quota_bound(bound))),
            Dimension::CostModel(_) => model_caps += 1,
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
