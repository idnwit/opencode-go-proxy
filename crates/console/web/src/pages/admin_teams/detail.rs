//! Team detail page and policy editor.

use ocp_console_usecases::AdminTeamView;
use sycamore::prelude::*;

use super::members::{add_member_panel, members_panel};
use super::quota_format::{allocation_summary, cost_cap_input, tokens_cap_input};

fn detail_header(view: &AdminTeamView) -> View {
    let name = view.name.clone();
    let crumb_name = view.name.clone();
    let member_label = if view.members.len() == 1 {
        "1 member".to_owned()
    } else {
        format!("{} members", view.members.len())
    };
    let subtitle = format!(
        "{} per member per month · {member_label} · {}",
        allocation_summary(&view.policy),
        crate::pages::team_usage::DERIVED_LABEL,
    );
    view! {
        header(class="fe-pagehead") {
            div {
                nav(class="fe-pagehead__crumb", "aria-label"="Breadcrumb") {
                    ol(class="fe-crumbs") {
                        li {
                            a(
                                class="fe-link",
                                href="/admin/teams",
                                "hx-get"="/admin/teams",
                                "hx-target"="main",
                                "hx-push-url"="true"
                            ) { "Teams" }
                        }
                        li("aria-current"="page") { (crumb_name) }
                    }
                }
                h1(class="fe-pagehead__title") {
                    (name)
                    " "
                    span(class="fe-badge fe-badge--info") { "team" }
                }
                div(class="fe-muted") { (subtitle) }
            }
        }
    }
}

/// State carried into the team detail policy editor for inline feedback and
/// preserved submitted values after a validation error.
#[derive(Clone, Default)]
pub(crate) struct TeamDetailState {
    /// Success banner text after a saved edit.
    pub notice: Option<String>,
    /// Inline error banner text after a rejected edit.
    pub error: Option<String>,
    /// Submitted team name when re-rendering an invalid form.
    pub name: Option<String>,
    /// Submitted cost cap text when re-rendering an invalid form.
    pub cost_dollars: Option<String>,
    /// Submitted token cap text when re-rendering an invalid form.
    pub tokens: Option<String>,
}

fn policy_editor_panel(view: &AdminTeamView, state: &TeamDetailState) -> View {
    let quota_url = format!("/admin/teams/{}", view.team_id.as_str());
    let name_value = state.name.clone().unwrap_or_else(|| view.name.clone());
    let cost_value = state
        .cost_dollars
        .clone()
        .unwrap_or_else(|| cost_cap_input(&view.policy));
    let tokens_value = state
        .tokens
        .clone()
        .unwrap_or_else(|| tokens_cap_input(&view.policy));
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
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") { h2(class="fe-panel__title") { "Team quota" } }
            div(class="fe-panel__body fe-stack") {
                (banner)
                form("hx-post"=quota_url, "hx-target"="main", "hx-swap"="outerHTML") {
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            label("for"="team-edit-name") { "Team name" }
                        }
                        div(class="fe-form-row__control") {
                            input(
                                class="fe-input",
                                id="team-edit-name",
                                name="name",
                                maxlength="64",
                                required=true,
                                value=name_value,
                                "aria-label"="Team name"
                            )
                        }
                    }
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            label("for"="team-edit-cost") {
                                "Monthly cost cap per member"
                            }
                            div(class="fe-help", id="team-edit-cost-help") {
                                "Dollar cap per member per month. Blank leaves the cost dimension unset."
                            }
                        }
                        div(class="fe-form-row__control") {
                            div(class="fe-input-group") {
                                span(class="fe-addon", "aria-hidden"="true") { "$" }
                                input(
                                    class="fe-input fe-input--mono",
                                    id="team-edit-cost",
                                    name="cost_total_dollars",
                                    inputmode="decimal",
                                    value=cost_value,
                                    placeholder="e.g. 50 — leave blank for no cost cap",
                                    "aria-describedby"="team-edit-cost-help"
                                )
                            }
                        }
                    }
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            label("for"="team-edit-tokens") {
                                "Monthly token cap per member (optional)"
                            }
                            div(class="fe-help", id="team-edit-tokens-help") {
                                "Hard ceiling on total tokens. Blank leaves the token dimension unset."
                            }
                        }
                        div(class="fe-form-row__control") {
                            div(class="fe-input-group") {
                                input(
                                    class="fe-input fe-input--mono",
                                    id="team-edit-tokens",
                                    name="tokens_total",
                                    inputmode="numeric",
                                    value=tokens_value,
                                    placeholder="e.g. 12000000 — leave blank for no token cap",
                                    "aria-describedby"="team-edit-tokens-help"
                                )
                                span(class="fe-addon fe-addon--suffix", "aria-hidden"="true") { "tokens" }
                            }
                        }
                    }
                    div(class="fe-form-row") {
                        div(class="fe-form-row__label") {
                            span(class="fe-help") {
                                "Changes apply to every member at their next request — enforcement recomputes from sources."
                            }
                        }
                        div(class="fe-form-row__control") {
                            button(
                                class="fe-btn fe-btn--primary",
                                r#type="submit",
                                "hx-disabled-elt"="this"
                            ) { "Save team quota" }
                        }
                    }
                }
            }
        }
    }
}

fn delete_panel(view: &AdminTeamView) -> View {
    let delete_url = format!("/admin/teams/{}/delete", view.team_id.as_str());
    let confirm = format!(
        "Delete team {}? Every member loses this allocation immediately. This cannot be undone.",
        view.name
    );
    let action_url = delete_url.clone();
    let hx_url = delete_url;
    view! {
        section(class="fe-panel fe-danger") {
            div(class="fe-panel__head") { h2(class="fe-panel__title") { "Delete team" } }
            div(class="fe-danger__row") {
                div {
                    div { strong { "Delete this team" } }
                    div(class="fe-help") {
                        "Removes the team and every membership; usage history is unaffected."
                    }
                }
                form(
                    method="post",
                    action=action_url,
                    "hx-post"=hx_url,
                    "hx-confirm"=confirm
                ) {
                    button(
                        class="fe-btn fe-btn--danger",
                        r#type="submit",
                        "hx-disabled-elt"="this"
                    ) { "Delete team" }
                }
            }
        }
    }
}

fn about_panel() -> View {
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") { h2(class="fe-panel__title") { "About team quota" } }
            div(class="fe-panel__body") {
                div(class="fe-help") {
                    "The team is a configuration convenience: one policy edited here is allocated to every member individually. Nothing is shared — each member burns only against their own sum of private quota plus team allocations. Membership is bare: add or remove people, nothing else."
                }
            }
        }
    }
}

/// Renders the team detail page: the unified usage anatomy derived over
/// current members first, then the team management panels
/// (`05-teams.md` team detail, `04-usage-views.md` unified anatomy).
pub(crate) fn render_detail(view: &AdminTeamView, state: &TeamDetailState) -> View {
    let add_url = format!("/admin/teams/{}/members", view.team_id.as_str());
    let header = detail_header(view);
    let sections = crate::pages::team_usage::sections_of(view);
    let pills = crate::pages::usage_sections::period_pills(&sections);
    let filters = crate::pages::usage_sections::filter_bar(&sections);
    let kpis = crate::pages::team_usage::kpi_row(view, &sections);
    let traffic = crate::pages::usage_sections::traffic_panel(&sections);
    let breakdown = crate::pages::usage_sections::breakdown_panel(&sections);
    let ranked = crate::pages::team_usage::members_ranked_panel(view);
    let recent = crate::pages::team_usage::recent_panel(view);
    let members = members_panel(view);
    let add_member = add_member_panel(view, add_url);
    let editor = policy_editor_panel(view, state);
    let delete = delete_panel(view);
    let about = about_panel();
    let content = view! {
        (header)
        (pills)
        (filters)
        (kpis)
        (traffic)
        (breakdown)
        (ranked)
        (recent)
        (members)
        (add_member)
        (editor)
        (delete)
        (about)
        div(id="request-drawer") {}
    };
    crate::shell::main_column(content)
}
