//! Teams list and create-team form.

use ocp_console_usecases::AdminTeamRow;
use ocp_kernel_quota::Dimension;
use sycamore::prelude::*;

use super::quota_format::{allocation_summary, burn_percent, finite};
use crate::components::{EmptyState, MeterTone, MiniMeter, Modal, bare_marker};
use crate::{fmt, ssr};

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
