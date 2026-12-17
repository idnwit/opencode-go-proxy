//! Admin teams list and team detail pages, copying `admin-teams.html` and
//! `admin-team-detail.html`.

use ocp_console_usecases::{AdminTeamRow, AdminTeamView};
use ocp_kernel_quota::{Dimension, QuotaBound};
use sycamore::prelude::*;

use crate::components::{EmptyState, MeterTone, MiniMeter, Modal, bare_marker};
use crate::fmt;
use crate::ssr;

fn allocation_summary(policy: &ocp_kernel_quota::QuotaPolicy) -> String {
    for (dimension, bound) in policy.iter() {
        if matches!(dimension, Dimension::TokensTotal) {
            return match bound {
                QuotaBound::Finite(amount) => format!("{} tokens", fmt::tokens(*amount)),
                QuotaBound::Unlimited => "unlimited tokens".to_owned(),
            };
        }
    }
    "no token cap".to_owned()
}

fn finite_total(policy: &ocp_kernel_quota::QuotaPolicy) -> Option<u64> {
    match policy.get(&Dimension::TokensTotal) {
        Some(QuotaBound::Finite(amount)) => Some(amount),
        _ => None,
    }
}

fn burn_meter(row: &AdminTeamRow) -> View {
    let Some(limit) = finite_total(&row.policy) else {
        let text = format!("{} burned", fmt::tokens(row.month_burn_tokens));
        return view! {
            div(class="month-usage") {
                div(class="month-tokens") { (text) }
            }
        };
    };
    let percent = if limit == 0 {
        100
    } else {
        u8::try_from(((row.month_burn_tokens.saturating_mul(100)) / limit).min(100)).unwrap_or(100)
    };
    let percent_text = format!("{percent}%");
    let label = format!(
        "{} / {}",
        fmt::tokens(row.month_burn_tokens),
        fmt::tokens(limit)
    );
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

/// Renders the teams list page with real rows.
pub(crate) fn render_list(rows: &[AdminTeamRow]) -> View {
    let body: View = if rows.is_empty() {
        let empty = view! {
            EmptyState(
                message="No teams yet. Create one to allocate one policy to a group of members at once."
            )
        };
        view! {
            tr {
                td(colspan="5") { (empty) }
            }
        }
    } else {
        let mut rendered = Vec::with_capacity(rows.len());
        for row in rows {
            let name = row.name.clone();
            let member_count = row.member_count.to_string();
            let allocation = allocation_summary(&row.policy);
            let burn = burn_meter(row);
            let href = format!("/admin/teams/{}", row.team_id.as_str());
            let hx_get = href.clone();
            rendered.push(view! {
                tr {
                    td {
                        strong(style="color:var(--text-strong);font-weight:500") { (name) }
                    }
                    td(class="mono tnum") { (member_count) }
                    td { (allocation) }
                    td { (burn) }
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
            h1 { "Teams" }
            button(
                class="btn btn-primary",
                r#type="button",
                "hx-get"="/admin/teams/new",
                "hx-target"="#team-dialog",
                "aria-label"="Create team"
            ) { "Create team" }
        }
        section(class="panel table-panel") {
            div(class="table-scroll") {
                table(class="data-table") {
                    thead {
                        tr {
                            th { "Name" }
                            th { "Members" }
                            th { "Granted per month" }
                            th { "This month burn" }
                            th { "Actions" }
                        }
                    }
                    tbody { (body) }
                }
            }
        }
        p(class="table-note") {
            "Each team allocates one policy to every member individually — nothing is shared. Burn is the sum of current members’ usage, informational only."
        }
        div(id="team-dialog") {}
    };
    crate::shell::main_column(content)
}

/// Renders the create-team dialog fragment.
pub(crate) fn create_form() -> String {
    ssr::render(move || {
        let cancel_attrs = bare_marker("data-close-dialog");
        view! {
            Modal(title_id="team-create-title", title="Create team") {
                form("hx-post"="/admin/teams", "hx-target"="#team-dialog") {
                    div(class="form-row") {
                        input(
                            class="inline-input",
                            name="name",
                            maxlength="64",
                            required=true,
                            placeholder="team name, e.g. engineering",
                            "aria-label"="Team name"
                        )
                    }
                    div(class="form-row") {
                        label(class="dim", "for"="team-tokens") {
                            "tokens per member / month"
                        }
                        input(
                            class="inline-input",
                            id="team-tokens",
                            name="tokens_total",
                            inputmode="numeric",
                            placeholder="e.g. 12000000",
                            "aria-label"="Tokens per member per month"
                        )
                    }
                    div(class="modal-actions") {
                        button(class="btn btn-ghost", r#type="button", ..cancel_attrs) { "Cancel" }
                        button(class="btn btn-primary", r#type="submit") { "Create" }
                    }
                }
            }
        }
    })
}

fn member_rows(view: &AdminTeamView) -> View {
    if view.members.is_empty() {
        let empty = view! {
            EmptyState(message="No members yet — add people by user id below.")
        };
        return view! {
            tr {
                td(colspan="3") { (empty) }
            }
        };
    }
    let team_id = view.team_id.as_str().to_owned();
    let team_name = view.name.clone();
    let mut rows = Vec::with_capacity(view.members.len());
    for member in &view.members {
        let display_name = member.display_name.clone();
        let email = member.email.clone();
        let tokens = format!("{} tokens", fmt::tokens(member.month_tokens));
        let url = format!("/admin/teams/{team_id}/members/{}", member.user_id.as_str());
        let confirm = format!("Remove {} from {team_name}?", member.display_name);
        rows.push(view! {
            tr {
                td(class="member-cell") {
                    strong { (display_name) }
                    span { (email) }
                }
                td {
                    div(class="month-usage") {
                        div(class="month-top") {
                            span(class="month-percent") { (tokens) }
                        }
                    }
                }
                td {
                    button(
                        class="btn-text",
                        r#type="button",
                        "hx-delete"=url,
                        "hx-target"="closest tr",
                        "hx-confirm"=confirm
                    ) { "remove" }
                }
            }
        });
    }
    View::from(rows)
}

/// Renders the team detail page with real member rows.
pub(crate) fn render_detail(view: &AdminTeamView) -> View {
    let team_id = view.team_id.as_str().to_owned();
    let name = view.name.clone();
    let subtitle = format!(
        "{} per member per month · {} members",
        allocation_summary(&view.policy),
        view.members.len()
    );
    let members = member_rows(view);
    let add_url = format!("/admin/teams/{team_id}/members");
    let content = view! {
        header(class="title-row", style="align-items:flex-end") {
            div {
                a(
                    class="back-link",
                    href="/admin/teams",
                    "hx-get"="/admin/teams",
                    "hx-target"="main"
                ) { "← Teams" }
                h1 { (name) }
                p(class="page-subtitle") { (subtitle) }
            }
        }
        section(class="panel table-panel") {
            div(class="panel-header") { h2(class="panel-title") { "Members" } }
            div(class="table-scroll") {
                table(class="data-table") {
                    thead {
                        tr {
                            th { "Member" }
                            th { "This month" }
                            th { "Actions" }
                        }
                    }
                    tbody { (members) }
                }
            }
        }
        section(class="panel", style="margin-top:20px") {
            div(class="panel-body") {
                form("hx-post"=add_url, "hx-target"="main") {
                    div(class="form-row") {
                        input(
                            class="inline-input",
                            name="user_id",
                            required=true,
                            placeholder="user id",
                            "aria-label"="User id"
                        )
                        button(class="btn btn-primary", r#type="submit") { "Add" }
                        span(class="form-note") {
                            "membership is bare — everyone gets the allocation above"
                        }
                    }
                }
            }
        }
        section(class="panel", style="margin-top:20px") {
            div(class="panel-header") { h2(class="panel-title") { "About team quota" } }
            div(class="panel-body") {
                p(class="chart-note", style="margin:0") {
                    "The team is a configuration convenience: one policy edited here is allocated to every member individually. Nothing is shared — each member burns only against their own sum of private quota plus team allocations. Membership is bare: add or remove people, nothing else."
                }
            }
        }
    };
    crate::shell::main_column(content)
}
