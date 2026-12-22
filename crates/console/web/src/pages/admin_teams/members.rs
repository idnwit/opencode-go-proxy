//! Team members panel and add-member form.

use ocp_console_usecases::AdminTeamView;
use sycamore::prelude::*;

use crate::components::EmptyState;
use crate::{fmt, ssr};

fn member_rows(
    team_id: &str,
    team_name: &str,
    members: &[ocp_console_usecases::TeamMemberRow],
) -> View {
    if members.is_empty() {
        let empty = view! {
            EmptyState(message="No members yet — add a member from the roster below.")
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="3") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(members.len());
    for member in members {
        let display_name = member.display_name.clone();
        let email = member.email.clone();
        let usage = format!(
            "{} est. cost · {} tokens",
            fmt::cost(member.month_cost_micro_usd),
            fmt::tokens(member.month_tokens)
        );
        let url = format!("/admin/teams/{team_id}/members/{}", member.user_id.as_str());
        let confirm = format!("Remove {} from {team_name}?", member.display_name);
        let aria = format!("Remove {} from team", member.display_name);
        let email_view: View = if email.is_empty() {
            View::new()
        } else {
            view! { div(class="fe-muted") { (email) } }
        };
        rows.push(view! {
            tr {
                td {
                    strong { (display_name) }
                    (email_view)
                }
                td(class="fe-mono") { (usage) }
                td(class="fe-table__actions fe-table__actions--visible") {
                    button(
                        class="fe-btn fe-btn--ghost fe-btn--sm",
                        r#type="button",
                        "hx-delete"=url,
                        "hx-target"="#team-members-panel",
                        "hx-swap"="outerHTML",
                        "hx-confirm"=confirm,
                        "hx-disabled-elt"="this",
                        "aria-label"=aria
                    ) { "remove" }
                }
            }
        });
    }
    View::from(rows)
}

fn members_panel_parts(
    team_id: &str,
    team_name: &str,
    members: &[ocp_console_usecases::TeamMemberRow],
) -> View {
    let rows = member_rows(team_id, team_name, members);
    let count_meta = if members.len() == 1 {
        "1 member".to_owned()
    } else {
        format!("{} members", members.len())
    };
    view! {
        section(class="fe-panel", id="team-members-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Members" }
                span(class="fe-panel__meta") { (count_meta) }
            }
            div(class="fe-table-wrap") {
                table(class="fe-table") {
                    thead {
                        tr {
                            th { "Member" }
                            th { "This month" }
                            th(class="num") { "Actions" }
                        }
                    }
                    tbody { (rows) }
                }
            }
        }
    }
}

pub(super) fn members_panel(view: &AdminTeamView) -> View {
    members_panel_parts(view.team_id.as_str(), &view.name, &view.members)
}

/// Renders the refreshed members panel fragment returned after a removal so
/// the empty state appears when the last member leaves.
pub(crate) fn members_panel_html(view: &AdminTeamView) -> String {
    let team_id = view.team_id.as_str().to_owned();
    let team_name = view.name.clone();
    let members = view.members.clone();
    ssr::render(move || members_panel_parts(&team_id, &team_name, &members))
}

/// Renders an inline error note for the add-member form target.
pub(crate) fn member_error_note(message: &str) -> String {
    let message = message.to_owned();
    ssr::render(move || {
        view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div { (message) }
            }
        }
    })
}

pub(super) fn add_member_panel(view: &AdminTeamView, add_url: String) -> View {
    let body: View = if view.available_members.is_empty() {
        view! {
            div(class="fe-help") {
                "All current members are already in this team, or nobody else has signed in yet. New members appear here after their first sign-in."
            }
        }
    } else {
        let candidates = view.available_members.clone();
        let mut options = vec![
            view! { option(value="", disabled=true, selected=true) { "Choose a member by name or email" } },
        ];
        for candidate in &candidates {
            let label = if candidate.email.is_empty() {
                candidate.display_name.clone()
            } else {
                format!("{} — {}", candidate.display_name, candidate.email)
            };
            let value = candidate.user_id.as_str().to_owned();
            options.push(view! {
                option(value=value) { (label) }
            });
        }
        view! {
            form(
                "hx-post"=add_url,
                "hx-target"="#team-member-error",
                "hx-swap"="innerHTML"
            ) {
                div(class="fe-form-row") {
                    div(class="fe-form-row__label") {
                        label("for"="team-member-select") { "Add member" }
                        span(class="fe-help") {
                            "Membership is bare — everyone gets the allocation above."
                        }
                    }
                    div(class="fe-form-row__control") {
                        div(class="fe-row") {
                            div(class="fe-spacer") {
                                select(
                                    class="fe-select",
                                    id="team-member-select",
                                    name="user_id",
                                    required=true,
                                    "aria-label"="Select a member to add"
                                ) {
                                    (options)
                                }
                            }
                            button(
                                class="fe-btn fe-btn--primary",
                                r#type="submit",
                                "hx-disabled-elt"="this"
                            ) { "Add member" }
                        }
                        div(id="team-member-error") {}
                    }
                }
            }
        }
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__body") { (body) }
        }
    }
}
