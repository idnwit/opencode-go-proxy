//! The admin fleet usage page, copying `admin-usage.html`.

use ocp_console_usecases::{AdminFleetView, Period};
use sycamore::prelude::*;

use crate::components::{EmptyState, PeriodPills, RankList, StatCard};
use crate::fmt;

fn member_rows(view: &AdminFleetView) -> View {
    if view.members.is_empty() {
        let empty = view! {
            EmptyState(
                message="No member usage yet — usage appears here as members start calling inference."
            )
        };
        return view! {
            tr {
                td(colspan="6") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.members.len());
    for row in &view.members {
        let user = row.user_id.clone();
        let href = format!("/admin/members/{}", row.user_id);
        let hx_get = href.clone();
        let tokens = fmt::tokens(row.tokens);
        let requests = row.requests.to_string();
        let cost = fmt::cost(row.cost_micro_usd);
        let share = format!("{}%", row.share_percent);
        rows.push(view! {
            tr {
                td(class="mono") { (user) }
                td(class="num") { (tokens) }
                td(class="num") { (requests) }
                td(class="num") { (cost) }
                td(class="num") { (share) }
                td {
                    a(href=href, "hx-get"=hx_get, "hx-target"="main") { "view" }
                }
            }
        });
    }
    View::from(rows)
}

fn page_header() -> View {
    view! {
        header(class="title-row") {
            h1 { "Fleet usage" }
            a(
                class="view-all",
                href="/admin/members",
                "hx-get"="/admin/members",
                "hx-target"="main"
            ) { "Manage quotas →" }
        }
    }
}

fn summary_cards(view: &AdminFleetView) -> View {
    let tokens_value = fmt::tokens(view.totals.input_tokens + view.totals.output_tokens);
    let requests_value = view.totals.requests.to_string();
    let members_value = view.members.len().to_string();
    let cost_value = format!("~{}", fmt::cost(view.totals.cost_micro_usd));
    view! {
        section(class="kpi-row", "aria-label"="Fleet usage summary") {
            StatCard(label="Fleet tokens", value=tokens_value)
            StatCard(label="Requests", value=requests_value)
            StatCard(label="Active members", value=members_value)
            StatCard(label="Est. cost", value=cost_value)
        }
    }
}

fn rank_panels(member_ranks: Vec<(String, u8)>, model_ranks: Vec<(String, u8)>) -> View {
    view! {
        section(class="rank-grid", "aria-label"="Fleet usage breakdowns") {
            article(class="panel") {
                div(class="panel-header") { h2(class="panel-title") { "Top members" } }
                div(class="panel-body") {
                    RankList(rows=member_ranks, empty_message="No fleet usage in this period yet.")
                }
            }
            article(class="panel") {
                div(class="panel-header") { h2(class="panel-title") { "By model" } }
                div(class="panel-body") {
                    RankList(rows=model_ranks, empty_message="No fleet usage in this period yet.")
                }
            }
        }
    }
}

fn member_table(rows: View) -> View {
    view! {
        section(class="panel table-panel") {
            div(class="panel-header") {
                h2(class="panel-title") { "Per member" }
                span(class="chart-note mono") { "data may lag a few seconds" }
            }
            div(class="table-scroll") {
                table(class="data-table") {
                    thead {
                        tr {
                            th { "Member" }
                            th(class="num") { "Tokens" }
                            th(class="num") { "Requests" }
                            th(class="num") { "Est. cost" }
                            th(class="num") { "Share" }
                            th {}
                        }
                    }
                    tbody { (rows) }
                }
            }
        }
    }
}

/// Renders the full `<main>` fragment for the fleet usage page.
pub(crate) fn render(view: &AdminFleetView, period: Period) -> View {
    let member_ranks: Vec<(String, u8)> = view
        .members
        .iter()
        .take(5)
        .map(|row| (row.user_id.clone(), row.share_percent))
        .collect();
    let model_ranks: Vec<(String, u8)> = view
        .models
        .iter()
        .take(5)
        .map(|row| (row.model.clone(), row.share_percent))
        .collect();
    let header = page_header();
    let cards = summary_cards(view);
    let ranks = rank_panels(member_ranks, model_ranks);
    let rows = member_table(member_rows(view));
    let content = view! {
        (header)
        PeriodPills(active=period, base="/admin/usage")
        (cards)
        (ranks)
        (rows)
    };
    crate::shell::main_column(content)
}
