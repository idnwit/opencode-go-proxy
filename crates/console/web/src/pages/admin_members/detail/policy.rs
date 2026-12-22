//! Effective quota summary, sources, and private policy editor.

use ocp_console_usecases::AdminMemberView;
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use sycamore::prelude::*;

use crate::components::{EmptyState, StatCard};
use crate::fmt;
use crate::pages::admin_teams::cost_cap_input;
use crate::pages::dashboard::dimension_label;

fn dimension_entries<'a>(
    entries: impl IntoIterator<Item = (&'a Dimension, &'a QuotaBound)>,
) -> Vec<String> {
    let mut parts = Vec::new();
    for (dimension, bound) in entries {
        let amount = fmt::quota_bound(bound);
        parts.push(format!("{} {}", dimension_label(dimension), amount));
    }
    parts
}

fn policy_summary(view: &AdminMemberView) -> String {
    let parts = dimension_entries(view.quota.iter());
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn source_rows(view: &AdminMemberView) -> View {
    if view.sources.is_empty() {
        let empty = view! {
            EmptyState(message="No quota sources — this member is fully blocked.")
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="3") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.sources.len());
    for (label, policy) in &view.sources {
        let entries = dimension_entries(policy.iter());
        let summary_cell = if entries.is_empty() {
            view! { td(class="fe-mono fe-muted") { "none" } }
        } else {
            let summary = entries.join(" · ");
            view! { td(class="fe-mono") { (summary) } }
        };
        let label = label.clone();
        rows.push(view! {
            tr {
                td { strong { (label) } }
                (summary_cell)
                td(class="fe-muted") { "face-value allocation" }
            }
        });
    }
    View::from(rows)
}

pub(super) fn summary_section(view: &AdminMemberView) -> View {
    let percent = view.cost.percent;
    let percent_text = format!("{percent}%");
    let limit = view
        .cost
        .limit
        .map_or_else(|| "unlimited".to_owned(), fmt::quota_cost);
    let used_value = fmt::quota_cost(view.cost.used);
    let used_sub = format!("est. cost · {} tokens", fmt::tokens(view.month_tokens));
    let summary = policy_summary(view);
    view! {
        section(
            class="fe-stats",
            "aria-label"="Member summary"
        ) {
            StatCard(
                label="This month",
                value=used_value,
                sub=used_sub
            )
            StatCard(
                label="Effective quota now",
                value=percent_text,
                meter=percent,
                warn=percent >= 100,
                sub="private + teams"
            )
            StatCard(
                label="Limit",
                value=limit,
                sub=summary
            )
        }
    }
}

pub(super) fn sources_section(view: &AdminMemberView) -> View {
    let sources = source_rows(view);
    let source_count = match view.sources.len() {
        1 => "1 source".to_owned(),
        n => format!("{n} sources"),
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Quota sources" }
                span(class="fe-panel__meta") { (source_count) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Source" }
                                th { "Allocation per month" }
                                th { "Note" }
                            }
                        }
                        tbody { (sources) }
                    }
                }
            }
            div(class="fe-panel__foot") {
                "Effective limit = private + face value of every team allocation. Usage is metered in aggregate against the effective limit — allocations are never consumed per source."
            }
        }
    }
}

/// State carried into the private policy editor for inline feedback and
/// preserved submitted values after a validation error.
#[derive(Clone, Default)]
pub(crate) struct MemberDetailState {
    /// Success banner text after a saved edit.
    pub notice: Option<String>,
    /// Inline error banner text after a rejected edit.
    pub error: Option<String>,
    /// Submitted cost cap text when re-rendering an invalid form.
    pub cost_dollars: Option<String>,
}

pub(super) fn policy_editor_section(
    quota_url: String,
    view: &AdminMemberView,
    state: &MemberDetailState,
) -> View {
    let empty_policy = QuotaPolicy::empty();
    let private = view.private_policy.as_ref().unwrap_or(&empty_policy);
    let cost_value = state
        .cost_dollars
        .clone()
        .unwrap_or_else(|| cost_cap_input(private));
    let banner: View = if let Some(error) = &state.error {
        let text = error.clone();
        view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div { (text) }
            }
        }
    } else if let Some(notice) = &state.notice {
        let text = notice.clone();
        view! {
            div(class="fe-alert fe-alert--ok", role="status") {
                span(class="fe-alert__tag") { "OK" }
                div { (text) }
            }
        }
    } else {
        View::new()
    };
    let policy_meta = match view.private_policy.as_ref() {
        Some(policy) => crate::pages::admin_members::compact_policy(policy),
        None => "unset".to_owned(),
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Edit private policy" }
                span(class="fe-panel__meta") { (policy_meta) }
            }
            div(class="fe-panel__body fe-stack") {
                (banner)
                form("hx-post"=quota_url, "hx-target"="main", "hx-swap"="outerHTML") {
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            label("for"="cost-total") {
                                "Monthly cost cap"
                            }
                            div(class="fe-help", id="cost-total-help") {
                                "Weights input, output, and cached tokens by price. Leave blank to remove the private policy."
                            }
                        }
                        div(class="fe-form-row__control") {
                            div(class="fe-input-group") {
                                span(class="fe-addon") { "$" }
                                input(
                                    class="fe-input fe-input--mono",
                                    id="cost-total",
                                    name="cost_total_dollars",
                                    inputmode="decimal",
                                    value=cost_value,
                                    placeholder="e.g. 50",
                                    "aria-describedby"="cost-total-help"
                                )
                            }
                        }
                    }
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            span(class="fe-help") {
                                "Applies at the next request — enforcement recomputes from sources."
                            }
                        }
                        div(class="fe-form-row__control") {
                            div(class="fe-row") {
                                button(
                                    class="fe-btn fe-btn--primary",
                                    r#type="submit",
                                    "hx-disabled-elt"="this"
                                ) { "Save private policy" }
                            }
                        }
                    }
                }
            }
        }
    }
}
