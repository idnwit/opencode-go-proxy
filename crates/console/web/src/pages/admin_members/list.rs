//! Members list page and its rows.

use ocp_console_usecases::AdminMemberRow;
use sycamore::prelude::*;

use crate::components::{EmptyState, MeterTone, MiniMeter, PillTone, StatusPill};
use crate::fmt;

use super::compact_policy;

fn member_meter(percent: u8, label: String) -> View {
    let percent_text = format!("{percent}%");
    view! {
        MiniMeter(
            percent=percent,
            percent_text=percent_text,
            label=label,
            tone=MeterTone::from_percent(percent)
        )
    }
}

fn member_status(enabled: bool) -> View {
    if enabled {
        view! { StatusPill(tone=PillTone::Ok, label="active") }
    } else {
        view! { StatusPill(tone=PillTone::Dim, label="inactive") }
    }
}

fn member_row(row: &AdminMemberRow) -> View {
    let cost_primary = row.cost_progress.limit.is_some();
    let progress = if cost_primary {
        row.cost_progress
    } else {
        row.progress
    };
    let percent = progress.percent;
    let label = if cost_primary {
        let limit = progress
            .limit
            .map(fmt::quota_cost)
            .unwrap_or_else(|| "∞".to_owned());
        format!("{} / {} cost", fmt::quota_cost(progress.used), limit)
    } else {
        let limit = progress
            .limit
            .map(fmt::tokens)
            .unwrap_or_else(|| "∞".to_owned());
        format!("{} / {} tokens", fmt::tokens(progress.used), limit)
    };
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
            view! { span(class="fe-mono") { (text) } }
        }
        None => view! { span(class="fe-mono fe-muted") { "none" } },
    };
    let teams = if row.teams.is_empty() {
        view! { span(class="fe-mono fe-muted") { "—" } }
    } else {
        let joined = row.teams.join(" · ");
        view! { span(class="fe-mono") { (joined) } }
    };
    let display_name = row.display_name.clone();
    let email = row.email.clone();
    let email_view = if email.is_empty() {
        View::new()
    } else {
        view! { div(class="fe-help") { (email) } }
    };
    let status = member_status(row.enabled);
    let user_id = row.user_id.as_str().to_owned();
    let href = format!("/admin/members/{user_id}");
    let hx_get = href.clone();
    let view_aria = format!("View {}", row.display_name);
    view! {
        tr {
            td {
                strong { (display_name) }
                (email_view)
            }
            td { (role_pill) }
            td { (status) }
            td { (private) }
            td { (teams) }
            td { (meter) }
            td(class="fe-table__actions fe-table__actions--visible") {
                a(
                    class="fe-btn fe-btn--ghost fe-btn--sm",
                    href=href,
                    "hx-get"=hx_get,
                    "hx-target"="main",
                    "hx-push-url"="true",
                    "aria-label"=view_aria
                ) { "view" }
            }
        }
    }
}

fn list_body(rows: &[AdminMemberRow]) -> View {
    if rows.is_empty() {
        let empty = view! {
            EmptyState(
                message="No members yet. Members appear here after their first sign-in."
            )
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="7") { (empty) }
            }
        };
    }
    let rendered: Vec<View> = rows.iter().map(member_row).collect();
    View::from(rendered)
}

/// Renders the members list with real roster rows.
pub(crate) fn render_list(rows: &[AdminMemberRow]) -> View {
    let body = list_body(rows);
    let count_label = match rows.len() {
        1 => "1 member".to_owned(),
        n => format!("{n} members"),
    };
    let content = view! {
        header(class="fe-pagehead") {
            div {
                h1(class="fe-pagehead__title") { "Members" }
                div(class="fe-muted") { "Manage member quotas, team memberships, and API tokens." }
            }
            span(class="fe-panel__meta") { (count_label) }
        }
        section(class="fe-panel") {
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Member" }
                                th { "Role" }
                                th { "Status" }
                                th { "Private quota" }
                                th { "Teams quota" }
                                th { "This month" }
                                th(class="num") { "Actions" }
                            }
                        }
                        tbody { (body) }
                    }
                }
            }
        }
    };
    crate::shell::main_column(content)
}
