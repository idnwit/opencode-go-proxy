//! Team usage sections of the unified anatomy (`/admin/teams/{id}`).
//!
//! `docs/specs/console/04-usage-views.md` unified anatomy rule 3: every
//! aggregate here is derived at query time over the members current at read
//! time — no team id is stamped on usage records — so the screen carries the
//! `derived · current members` honesty label on the header and the
//! team-specific panels.

use ocp_console_usecases::{AdminTeamView, TeamMemberUsageRow};
use sycamore::prelude::*;

use crate::components::{EmptyState, RequestTable, StatCard};
use crate::fmt;
use crate::pages::usage_sections::{self, UsageSections};

/// The honesty label required by unified anatomy rule 3.
pub(crate) const DERIVED_LABEL: &str = "derived · current members";

/// Projects the team view's usage assembly into the shared sections shape.
pub(crate) fn sections_of(view: &AdminTeamView) -> UsageSections {
    UsageSections {
        base_path: format!("/admin/teams/{}", view.team_id.as_str()),
        period: view.usage.period,
        model_filter: view.usage.model_filter.clone(),
        models_available: view.usage.models_available.clone(),
        totals: view.usage.totals,
        traffic: view.usage.traffic.clone(),
        breakdown: view.usage.breakdown.clone(),
    }
}

/// Team KPI row: member count plus the shared usage cards.
pub(crate) fn kpi_row(view: &AdminTeamView, sections: &UsageSections) -> View {
    let member_count = view.usage.members.len().to_string();
    let mut cards = vec![view! {
        StatCard(label="Members", value=member_count, sub="current membership")
    }];
    cards.extend(usage_sections::kpi_cards(sections));
    let cards = View::from(cards);
    view! {
        section(class="fe-stats", "aria-label"="Team usage summary") {
            (cards)
        }
        p(class="fe-help") {
            "Sums over current members only — membership is mutable and removing a member retroactively changes team burn."
        }
    }
}

fn member_row(row: &TeamMemberUsageRow) -> View {
    let name = row.display_name.clone();
    let email = row.email.clone();
    let requests = row.requests.to_string();
    let tokens = fmt::tokens(row.tokens);
    let cost = format!("~{}", fmt::cost(row.cost_micro_usd));
    let grant = match row.grant_used_percent {
        Some(percent) => format!("{percent}%"),
        None => "—".to_owned(),
    };
    let share = format!("{}%", row.share_percent);
    let email_view: View = if email.is_empty() {
        View::new()
    } else {
        view! { div(class="fe-muted") { (email) } }
    };
    view! {
        tr {
            td {
                strong { (name) }
                (email_view)
            }
            td(class="num") { (requests) }
            td(class="num") { (tokens) }
            td(class="num") { (cost) }
            td(class="num") { (grant) }
            td(class="num") { (share) }
        }
    }
}

/// Members ranked by window usage: requests, tokens, est. cost, grant-used
/// against the team's own per-member cap, share of team total.
pub(crate) fn members_ranked_panel(view: &AdminTeamView) -> View {
    let body: View = if view.usage.members.is_empty() {
        let empty = view! {
            EmptyState(message="No members in this team yet — usage derives over current members only.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="6") { (empty) }
            }
        }
    } else {
        let rendered: Vec<View> = view.usage.members.iter().map(member_row).collect();
        View::from(rendered)
    };
    let meta = format!("ranked by tokens · {DERIVED_LABEL}");
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Members by usage" }
                span(class="fe-panel__meta") { (meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Member" }
                            th(class="num") { "Requests" }
                            th(class="num") { "Tokens" }
                            th(class="num") { "Est. cost" }
                            th(class="num") { "Grant used" }
                            th(class="num") { "Share" }
                        } }
                        tbody { (body) }
                    }
                }
                p(class="fe-help", style="margin:var(--space-3) var(--space-4)") {
                    "Grant used is each member's own month burn against this team's per-member cap — nothing is shared between members."
                }
            }
        }
    }
}

/// Recent requests fanned out over current members' live entries.
pub(crate) fn recent_panel(view: &AdminTeamView) -> View {
    let meta = format!("live ring buffer · {DERIVED_LABEL}");
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Recent requests" }
                span(class="fe-panel__meta") { (meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                RequestTable(
                    rows=view.usage.recent.clone(),
                    cost_heading="Est. cost",
                    empty_message="No live requests across current members — the ring buffer holds the newest 1000 per member only."
                )
            }
        }
    }
}
