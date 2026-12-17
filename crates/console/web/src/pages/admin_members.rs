//! Admin members list and member drill-down pages, copying `admin-members.html`
//! and `admin-member-detail.html`.

use ocp_console_usecases::{AdminMemberView, RequestRow};
use ocp_kernel_quota::QuotaBound;
use sycamore::prelude::*;

use crate::components::{
    EmptyState, MeterTone, MiniMeter, PillTone, RequestTable, StatCard, StatusPill,
};
use crate::fmt;
use crate::pages::dashboard::dimension_label;

/// Compact policy format: `500k total · $50 cost · 2 model caps`.
pub(crate) fn compact_policy(policy: &ocp_kernel_quota::QuotaPolicy) -> String {
    use ocp_kernel_quota::Dimension;
    let mut parts = Vec::new();
    let mut model_caps = 0usize;
    for (dimension, bound) in policy.iter() {
        let format_amount = |micro_cost: bool, amount: &QuotaBound| match amount {
            QuotaBound::Finite(amount) if micro_cost => fmt::cost(*amount),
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

fn member_meter(percent: u8, label: String) -> View {
    let percent_text = format!("{percent}%");
    let gauge = view! {
        MiniMeter(
            percent=percent,
            percent_text=percent_text,
            label=label,
            tone=MeterTone::from_percent(percent)
        )
    };
    view! {
        div(class="month-usage") { (gauge) }
    }
}

/// Renders the members list with real roster rows.
pub(crate) fn render_list(rows: &[ocp_console_usecases::AdminMemberRow]) -> View {
    let body: View = if rows.is_empty() {
        let empty = view! {
            EmptyState(
                message="No members yet. Members appear here after their first sign-in."
            )
        };
        view! {
            tr {
                td(colspan="6") { (empty) }
            }
        }
    } else {
        let mut rendered = Vec::with_capacity(rows.len());
        for row in rows {
            let percent = row.progress.percent;
            let label = format!(
                "{} / {} tokens",
                fmt::tokens(row.progress.used),
                row.progress
                    .limit
                    .map(fmt::tokens)
                    .unwrap_or_else(|| "∞".to_owned())
            );
            let meter = member_meter(percent, label);
            let role_pill = match row.role {
                ocp_kernel_accounts::Role::Admin => {
                    view! { StatusPill(tone=PillTone::Info, label="admin") }
                }
                ocp_kernel_accounts::Role::Member => {
                    view! { StatusPill(tone=PillTone::Dim, label="member") }
                }
            };
            let private = match row.private_policy.as_ref() {
                Some(policy) => {
                    let text = compact_policy(policy);
                    view! { (text) }
                }
                None => view! { span(class="mono dim") { "none" } },
            };
            let teams = if row.teams.is_empty() {
                view! { span(class="mono dim") { "—" } }
            } else {
                let joined = row.teams.join(" · ");
                view! { span(class="mono") { (joined) } }
            };
            let display_name = row.display_name.clone();
            let email = row.email.clone();
            let user_id = row.user_id.as_str().to_owned();
            let href = format!("/admin/members/{user_id}");
            let hx_get = href.clone();
            rendered.push(view! {
                tr {
                    td(class="member-cell") {
                        strong { (display_name) }
                        span { (email) }
                    }
                    td { (role_pill) }
                    td { (private) }
                    td { (teams) }
                    td { (meter) }
                    td {
                        a(href=href, "hx-get"=hx_get, "hx-target"="main") { "view" }
                    }
                }
            });
        }
        View::from(rendered)
    };
    let content = view! {
        header(class="title-row") {
            h1 { "Members" }
        }
        section(class="panel table-panel") {
            div(class="table-scroll") {
                table(class="data-table") {
                    thead {
                        tr {
                            th { "Member" }
                            th { "Role" }
                            th { "Private quota" }
                            th { "Teams quota" }
                            th { "This month" }
                            th { "Actions" }
                        }
                    }
                    tbody { (body) }
                }
            }
        }
    };
    crate::shell::main_column(content)
}

fn policy_summary(view: &AdminMemberView) -> String {
    let mut parts = Vec::new();
    for (dimension, bound) in view.quota.iter() {
        let amount = match bound {
            QuotaBound::Finite(amount) => fmt::tokens(*amount),
            QuotaBound::Unlimited => "unlimited".to_owned(),
        };
        parts.push(format!("{} {}", dimension_label(dimension), amount));
    }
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
        let mut parts = Vec::new();
        for (dimension, bound) in policy.iter() {
            let amount = match bound {
                QuotaBound::Finite(amount) => fmt::tokens(*amount),
                QuotaBound::Unlimited => "unlimited".to_owned(),
            };
            parts.push(format!("{} {}", dimension_label(dimension), amount));
        }
        let label = label.clone();
        let summary = parts.join(" · ");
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
        let action = if token.active {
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
        } else {
            view! { span(class="mono dim") { "—" } }
        };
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

/// Renders the member drill-down (`L4 detail` layout).
pub(crate) fn render_detail(view: &AdminMemberView, recent: &[RequestRow], now_unix: u64) -> View {
    let _ = now_unix;
    let percent = view.total.percent;
    let percent_text = format!("{percent}%");
    let limit = view
        .total
        .limit
        .map(fmt::tokens)
        .unwrap_or_else(|| "unlimited".to_owned());
    let summary = policy_summary(view);
    let used_tokens = fmt::tokens(view.total.used);
    let display = view.display_name.clone();
    let email = view.email.clone();
    let quota_url = format!("/admin/members/{}/quota", view.user_id.as_str());
    let sources = source_rows(view);
    let tokens = token_rows(view);
    let content = view! {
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
        section(class="panel table-panel", style="margin-top:20px") {
            div(class="panel-header") { h2(class="panel-title") { "Request history" } }
            RequestTable(
                rows=recent.to_vec(),
                cost_heading="Cost",
                empty_message="No requests this month."
            )
        }
    };
    crate::shell::main_column(content)
}
