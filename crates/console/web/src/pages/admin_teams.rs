//! Admin teams list and team detail pages, copying `admin-teams.html` and
//! `admin-team-detail.html`.

use ocp_console_usecases::{AdminTeamRow, AdminTeamView};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use sycamore::prelude::*;

use crate::components::{EmptyState, MeterTone, MiniMeter, Modal, bare_marker};
use crate::fmt;
use crate::pages::dashboard::dimension_label;
use crate::ssr;

/// Formats the raw dollar value for a prefilled policy input without `$`.
pub(crate) fn cost_cap_input(policy: &QuotaPolicy) -> String {
    match policy.get(&Dimension::CostTotal) {
        Some(QuotaBound::Finite(micro)) => {
            if micro % 1_000_000 == 0 {
                format!("{}", micro / 1_000_000)
            } else {
                let text = format!("{:.2}", micro as f64 / 1_000_000.0);
                let trimmed = text.trim_end_matches('0').trim_end_matches('.');
                trimmed.to_owned()
            }
        }
        _ => String::new(),
    }
}

/// Formats the raw token count for a prefilled policy input.
pub(crate) fn tokens_cap_input(policy: &QuotaPolicy) -> String {
    match policy.get(&Dimension::TokensTotal) {
        Some(QuotaBound::Finite(amount)) => amount.to_string(),
        _ => String::new(),
    }
}

fn allocation_summary(policy: &QuotaPolicy) -> String {
    let parts: Vec<String> = policy
        .iter()
        .map(|(dimension, bound)| {
            format!(
                "{} {}",
                dimension_label(dimension),
                fmt::quota_bound(dimension, bound)
            )
        })
        .collect();
    if parts.is_empty() {
        "no allocation".to_owned()
    } else {
        parts.join(" · ")
    }
}

fn burn_percent(used: u64, limit: u64) -> u8 {
    if limit == 0 {
        100
    } else {
        used.saturating_mul(100)
            .checked_div(limit)
            .map_or(100, |value| u8::try_from(value.min(100)).unwrap_or(100))
    }
}

fn finite(policy: &QuotaPolicy, dimension: &Dimension) -> Option<u64> {
    match policy.get(dimension) {
        Some(QuotaBound::Finite(amount)) => Some(amount),
        _ => None,
    }
}

fn burn_meter(row: &AdminTeamRow) -> View {
    if let Some(limit) = finite(&row.policy, &Dimension::CostTotal) {
        let percent = burn_percent(row.month_burn_cost_micro_usd, limit);
        let percent_text = format!("{percent}%");
        let mut label = format!(
            "{} / {} cost · {} tokens",
            fmt::quota_cost(row.month_burn_cost_micro_usd),
            fmt::quota_cost(limit),
            fmt::tokens(row.month_burn_tokens)
        );
        if let Some(token_limit) = finite(&row.policy, &Dimension::TokensTotal) {
            label = format!(
                "{} / {} cost · {} / {} tokens",
                fmt::quota_cost(row.month_burn_cost_micro_usd),
                fmt::quota_cost(limit),
                fmt::tokens(row.month_burn_tokens),
                fmt::tokens(token_limit)
            );
        }
        return view! {
            MiniMeter(
                percent=percent,
                percent_text=percent_text,
                label=label,
                tone=MeterTone::from_percent(percent)
            )
        };
    }
    if let Some(limit) = finite(&row.policy, &Dimension::TokensTotal) {
        let percent = burn_percent(row.month_burn_tokens, limit);
        let percent_text = format!("{percent}%");
        let label = format!(
            "{} / {} tokens · {} est. cost",
            fmt::tokens(row.month_burn_tokens),
            fmt::tokens(limit),
            fmt::cost(row.month_burn_cost_micro_usd)
        );
        return view! {
            MiniMeter(
                percent=percent,
                percent_text=percent_text,
                label=label,
                tone=MeterTone::from_percent(percent)
            )
        };
    }
    let tokens = format!("{} tokens", fmt::tokens(row.month_burn_tokens));
    let cost = format!("{} est. cost", fmt::cost(row.month_burn_cost_micro_usd));
    view! {
        div {
            div(class="fe-mono") { (tokens) }
            div(class="fe-muted") { (cost) }
        }
    }
}

fn team_row(row: &AdminTeamRow) -> View {
    let name = row.name.clone();
    let member_count = row.member_count.to_string();
    let allocation = allocation_summary(&row.policy);
    let has_allocation = row.policy.iter().next().is_some();
    let burn = burn_meter(row);
    let href = format!("/admin/teams/{}", row.team_id.as_str());
    let hx_get = href.clone();
    let view_aria = format!("View {}", row.name);
    let allocation_view: View = if has_allocation {
        view! { span(class="fe-mono") { (allocation) } }
    } else {
        view! { span(class="missing") { (allocation) } }
    };
    view! {
        tr {
            td {
                strong { (name) }
            }
            td(class="num") { (member_count) }
            td { (allocation_view) }
            td { (burn) }
            td(class="fe-table__actions fe-table__actions--visible") {
                a(
                    class="fe-link",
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

fn create_button() -> View {
    view! {
        button(
            class="fe-btn fe-btn--primary",
            r#type="button",
            "hx-get"="/admin/teams/new",
            "hx-target"="#team-dialog",
            "hx-swap"="innerHTML",
            "aria-label"="Create team"
        ) { "Create team" }
    }
}

fn list_body(rows: &[AdminTeamRow]) -> View {
    if rows.is_empty() {
        let action = create_button();
        let empty = view! {
            EmptyState(
                message="No teams yet. Create one to allocate one quota policy to a group of members at once.",
                action=action
            )
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="5") { (empty) }
            }
        };
    }
    let rendered: Vec<View> = rows.iter().map(team_row).collect();
    View::from(rendered)
}

/// Renders the teams list page with real rows.
pub(crate) fn render_list(rows: &[AdminTeamRow]) -> View {
    let body = list_body(rows);
    let content = view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Teams" }
            (create_button())
        }
        div(class="fe-table-wrap") {
            table(class="fe-table") {
                thead {
                    tr {
                        th { "Name" }
                        th(class="num") { "Members" }
                        th { "Granted per month" }
                        th { "This month burn" }
                        th(class="num") { "Actions" }
                    }
                }
                tbody { (body) }
            }
        }
        div(class="fe-help") {
            "Each team allocates one policy to every member individually — nothing is shared. Cost caps are the primary quota; token caps are optional hard ceilings. Burn is the sum of current members’ usage, informational only."
        }
        div(id="team-dialog") {}
    };
    crate::shell::main_column(content)
}

/// Renders the create-team dialog fragment.
pub(crate) fn create_form() -> String {
    create_form_with_error(None, "", "", "")
}

/// Renders the create-team dialog with inline validation error and preserved
/// submitted values.
pub(crate) fn create_form_with_error(
    error: Option<&str>,
    name: &str,
    cost_dollars: &str,
    tokens: &str,
) -> String {
    let error = error.map(str::to_owned);
    let name = name.to_owned();
    let cost_dollars = cost_dollars.to_owned();
    let tokens = tokens.to_owned();
    ssr::render(move || {
        let cancel_attrs = bare_marker("data-close-dialog");
        let focus_attrs = bare_marker("autofocus");
        let error_view: View = match error {
            Some(message) => view! {
                div(class="fe-alert fe-alert--err", role="alert") {
                    span(class="fe-alert__tag") { "ERROR" }
                    div { (message) }
                }
            },
            None => View::new(),
        };
        view! {
            Modal(title_id="team-create-title", title="Create team") {
                form(
                    class="fe-stack",
                    "hx-post"="/admin/teams",
                    "hx-target"="#team-dialog",
                    "hx-swap"="innerHTML"
                ) {
                    (error_view)
                    div(class="fe-field") {
                        label("for"="team-name") { "Team name" }
                        input(
                            class="fe-input",
                            id="team-name",
                            name="name",
                            maxlength="64",
                            required=true,
                            ..focus_attrs,
                            value=name,
                            placeholder="e.g. engineering",
                            "aria-label"="Team name"
                        )
                    }
                    div(class="fe-field") {
                        label("for"="team-cost") {
                            "Monthly cost cap per member"
                        }
                        div(class="fe-input-group") {
                            span(class="fe-addon", "aria-hidden"="true") { "$" }
                            input(
                                class="fe-input fe-input--mono",
                                id="team-cost",
                                name="cost_total_dollars",
                                inputmode="decimal",
                                value=cost_dollars,
                                placeholder="e.g. 50 — leave blank for no cost cap",
                                "aria-describedby"="team-cost-help"
                            )
                        }
                        div(class="fe-help", id="team-cost-help") {
                            "Preferred primary quota: weights input, output, and cached tokens by price."
                        }
                    }
                    div(class="fe-field") {
                        label("for"="team-tokens") {
                            "Monthly token cap per member (optional)"
                        }
                        div(class="fe-input-group") {
                            input(
                                class="fe-input fe-input--mono",
                                id="team-tokens",
                                name="tokens_total",
                                inputmode="numeric",
                                value=tokens,
                                placeholder="e.g. 12000000 — leave blank for no token cap",
                                "aria-describedby"="team-tokens-help"
                            )
                            span(class="fe-addon fe-addon--suffix", "aria-hidden"="true") { "tokens" }
                        }
                        div(class="fe-help", id="team-tokens-help") {
                            "Leave both blank to create the team with no finite allocation; you can edit team quota later."
                        }
                    }
                    div(class="fe-dialog__foot") {
                        button(class="fe-btn fe-btn--ghost", r#type="button", ..cancel_attrs) { "Cancel" }
                        button(
                            class="fe-btn fe-btn--primary",
                            r#type="submit",
                            "hx-disabled-elt"="this"
                        ) { "Create team" }
                    }
                }
            }
        }
    })
}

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

fn members_panel(view: &AdminTeamView) -> View {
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

fn add_member_panel(view: &AdminTeamView, add_url: String) -> View {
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
