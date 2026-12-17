//! Members list page and its rows.

use ocp_console_usecases::AdminMemberRow;
use sycamore::prelude::*;

use crate::components::{EmptyState, MeterTone, MiniMeter, PillTone, StatusPill};
use crate::fmt;

use super::compact_policy;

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

fn member_row(row: &AdminMemberRow) -> View {
    let percent = row.progress.percent;
    let limit = row
        .progress
        .limit
        .map(fmt::tokens)
        .unwrap_or_else(|| "∞".to_owned());
    let label = format!("{} / {} tokens", fmt::tokens(row.progress.used), limit);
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
    view! {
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
                td(colspan="6") { (empty) }
            }
        };
    }
    let rendered: Vec<View> = rows.iter().map(member_row).collect();
    View::from(rendered)
}

/// Renders the members list with real roster rows.
pub(crate) fn render_list(rows: &[AdminMemberRow]) -> View {
    let body = list_body(rows);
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
