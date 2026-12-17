//! Member drill-down page and its section helpers.

use ocp_console_usecases::{AdminMemberView, RequestRow, TokenRow};
use ocp_kernel_quota::QuotaBound;
use sycamore::prelude::*;

use crate::components::{EmptyState, PillTone, RequestTable, StatCard, StatusPill};
use crate::fmt;
use crate::pages::dashboard::dimension_label;

fn dimension_entries<'a>(
    entries: impl IntoIterator<Item = (&'a ocp_kernel_quota::Dimension, &'a QuotaBound)>,
) -> Vec<String> {
    let mut parts = Vec::new();
    for (dimension, bound) in entries {
        let amount = match bound {
            QuotaBound::Finite(amount) => fmt::tokens(*amount),
            QuotaBound::Unlimited => "unlimited".to_owned(),
        };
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
                td(colspan="3") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.sources.len());
    for (label, policy) in &view.sources {
        let summary = dimension_entries(policy.iter()).join(" · ");
        let label = label.clone();
        rows.push(view! {
            tr {
                td(class="member-cell") { strong { (label) } }
                td(class="mono") { (summary) }
                td(class="dim", style="font-size:var(--text-sm)") { "face-value allocation" }
            }
        });
    }
    View::from(rows)
}

fn token_action(view: &AdminMemberView, token: &TokenRow) -> View {
    if !token.active {
        return view! { span(class="mono dim") { "—" } };
    }
    let url = format!(
        "/admin/members/{}/tokens/{}",
        view.user_id.as_str(),
        token.id.as_str()
    );
    let confirm = format!("Revoke token {}?", token.name);
    view! {
        button(
            class="btn btn-ghost",
            r#type="button",
            "hx-delete"=url,
            "hx-target"="main",
            "hx-confirm"=confirm
        ) { "revoke" }
    }
}

fn token_rows(view: &AdminMemberView) -> View {
    if view.tokens.is_empty() {
        let empty = view! {
            EmptyState(message="No tokens yet — members create their own tokens.")
        };
        return view! {
            tr {
                td(colspan="4") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.tokens.len());
    for token in &view.tokens {
        let name = token.name.clone();
        let masked = token.masked.clone();
        let status = if token.active {
            view! { StatusPill(tone=PillTone::Ok, label="active") }
        } else {
            view! { StatusPill(tone=PillTone::Dim, label="revoked") }
        };
        let action = token_action(view, token);
        rows.push(view! {
            tr {
                td { (name) }
                td(class="mono") { (masked) }
                td { (status) }
                td { (action) }
            }
        });
    }
    View::from(rows)
}

fn detail_header(view: &AdminMemberView) -> View {
    let display = view.display_name.clone();
    let email = view.email.clone();
    view! {
        header(class="title-row", style="align-items:flex-end") {
            div {
                a(
                    class="back-link",
                    href="/admin/members",
                    "hx-get"="/admin/members",
                    "hx-target"="main"
                ) { "← Members" }
                h1 { (display) }
                p(class="page-subtitle") { (email) }
            }
        }
    }
}

fn summary_section(view: &AdminMemberView) -> View {
    let percent = view.total.percent;
    let percent_text = format!("{percent}%");
    let limit = view
        .total
        .limit
        .map(fmt::tokens)
        .unwrap_or_else(|| "unlimited".to_owned());
    let summary = policy_summary(view);
    let used_tokens = fmt::tokens(view.total.used);
    view! {
        section(
            class="kpi-row",
            style="grid-template-columns:repeat(3,minmax(0,1fr))",
            "aria-label"="Member summary"
        ) {
            StatCard(
                label="This month",
                value=used_tokens,
                sub="tokens"
            )
            StatCard(
                label="Effective quota now",
                value=percent_text,
                meter=percent,
                sub="private + teams"
            )
            StatCard(
                label="Limit",
                value=limit,
                sub=summary,
                sub_mono=true,
                sub_style="font-size:var(--text-xs)"
            )
        }
    }
}

fn sources_section(view: &AdminMemberView) -> View {
    let sources = source_rows(view);
    view! {
        section(class="panel table-panel", style="margin-bottom:20px") {
            div(class="panel-header") { h2(class="panel-title") { "Quota sources" } }
            div(class="table-scroll") {
                table(class="data-table") {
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
            div(
                class="panel-body",
                style="padding-top:12px;border-top:1px solid var(--border)"
            ) {
                p(class="chart-note", style="margin:0") {
                    "Effective limit = private + face value of every team allocation. Usage is metered in aggregate against the effective limit — allocations are never consumed per source."
                }
            }
        }
    }
}

fn policy_editor_section(quota_url: String) -> View {
    view! {
        section(class="panel") {
            div(class="panel-header") { h2(class="panel-title") { "Edit private policy" } }
            div(class="panel-body") {
                form("hx-post"=quota_url, "hx-target"="main") {
                    div(class="form-row") {
                        label(class="dim", "for"="tokens-total") { "tokens total / month" }
                        input(
                            class="inline-input",
                            id="tokens-total",
                            name="tokens_total",
                            inputmode="numeric",
                            placeholder="e.g. 2000000 — empty removes the cap",
                            "aria-label"="Tokens total per month"
                        )
                    }
                    div(class="form-row") {
                        label(class="dim", "for"="cost-total") { "cost cap / month" }
                        span(class="dim mono") { "$" }
                        input(
                            class="inline-input policy-cost-input",
                            id="cost-total",
                            name="cost_total_dollars",
                            inputmode="decimal",
                            placeholder="e.g. 50",
                            "aria-label"="Cost cap in dollars per month"
                        )
                    }
                    div(class="form-row") {
                        button(class="btn btn-primary", r#type="submit") { "Save private policy" }
                        span(class="form-note") {
                            "applies within seconds — enforcement recomputes on every request"
                        }
                    }
                }
            }
        }
    }
}

fn tokens_section(view: &AdminMemberView) -> View {
    let tokens = token_rows(view);
    view! {
        section(class="panel table-panel", style="margin-top:20px") {
            div(class="panel-header") { h2(class="panel-title") { "Tokens" } }
            div(class="table-scroll") {
                table(class="data-table") {
                    thead {
                        tr {
                            th { "Name" }
                            th { "Prefix" }
                            th { "Status" }
                            th { "Actions" }
                        }
                    }
                    tbody { (tokens) }
                }
            }
        }
    }
}

fn history_section(recent: &[RequestRow]) -> View {
    view! {
        section(class="panel table-panel", style="margin-top:20px") {
            div(class="panel-header") { h2(class="panel-title") { "Request history" } }
            RequestTable(
                rows=recent.to_vec(),
                cost_heading="Cost",
                empty_message="No requests this month."
            )
        }
    }
}

/// Renders the member drill-down (`L4 detail` layout).
pub(crate) fn render_detail(view: &AdminMemberView, recent: &[RequestRow], now_unix: u64) -> View {
    let _ = now_unix;
    let quota_url = format!("/admin/members/{}/quota", view.user_id.as_str());
    let header = detail_header(view);
    let summary = summary_section(view);
    let sources = sources_section(view);
    let editor = policy_editor_section(quota_url);
    let tokens = tokens_section(view);
    let history = history_section(recent);
    let content = view! {
        (header)
        (summary)
        (sources)
        (editor)
        (tokens)
        (history)
    };
    crate::shell::main_column(content)
}
