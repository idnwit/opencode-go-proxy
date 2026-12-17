//! The admin fleet usage page, copying `admin-usage.html`.

use ocp_console_usecases::{AdminFleetView, Period};
use sycamore::prelude::*;

use crate::components::{EmptyState, PeriodPills, RankList, StatCard};
use crate::fmt;
use crate::pages::dashboard::{speed_subline, stat_with_opt_sub, tokens_subline};

fn member_rows(view: &AdminFleetView) -> View {
    if view.members.is_empty() {
        let empty = view! {
            EmptyState(
                message="No member usage yet — usage appears here as members start calling inference."
            )
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="6") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.members.len());
    for row in &view.members {
        let display = row.display_name.clone();
        let email = row.email.clone();
        let member_cell: View = if email.is_empty() && display == row.user_id {
            view! { span(class="fe-mono") { (display) } }
        } else if email.is_empty() {
            view! { strong { (display) } }
        } else {
            view! {
                div(style="padding:var(--space-2) 0") {
                    strong { (display) }
                    div(class="fe-muted", style="font-size:12px;line-height:16px") { (email) }
                }
            }
        };
        let href = format!("/admin/members/{}", row.user_id);
        let hx_get = href.clone();
        let tokens = fmt::tokens(row.tokens);
        let requests = row.requests.to_string();
        let cost = fmt::cost(row.cost_micro_usd);
        let share = format!("{}%", row.share_percent);
        rows.push(view! {
            tr {
                td { (member_cell) }
                td(class="num") { (tokens) }
                td(class="num") { (requests) }
                td(class="num") { (cost) }
                td(class="num") { (share) }
                td(class="fe-table__actions fe-table__actions--visible") {
                    a(
                        class="fe-link",
                        href=href,
                        "hx-get"=hx_get,
                        "hx-target"="main",
                        "hx-push-url"="true"
                    ) { "view" }
                }
            }
        });
    }
    View::from(rows)
}

fn page_header() -> View {
    view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Fleet usage" }
            a(
                class="fe-link",
                href="/admin/members",
                "hx-get"="/admin/members",
                "hx-target"="main",
                "hx-push-url"="true"
            ) { "Manage quotas →" }
        }
    }
}

fn summary_cards(view: &AdminFleetView) -> View {
    let tokens_card = stat_with_opt_sub(
        "Fleet tokens",
        fmt::tokens(view.totals.input_tokens + view.totals.output_tokens),
        tokens_subline(&view.totals),
    );
    let requests_card = stat_with_opt_sub(
        "Requests",
        view.totals.requests.to_string(),
        speed_subline(&view.totals),
    );
    let members_value = view.members.len().to_string();
    let cost_value = format!("~{}", fmt::cost(view.totals.cost_micro_usd));
    view! {
        section(class="fe-stats", "aria-label"="Fleet usage summary") {
            (tokens_card)
            (requests_card)
            StatCard(label="Active members", value=members_value)
            StatCard(label="Est. cost", value=cost_value)
        }
    }
}

fn rank_panels(member_ranks: Vec<(String, u8)>, model_ranks: Vec<(String, u8)>) -> View {
    view! {
        section(class="fe-grid fe-grid--2", "aria-label"="Fleet usage breakdowns") {
            article(class="fe-panel") {
                div(class="fe-panel__head") { h2(class="fe-panel__title") { "Top members" } }
                div(class="fe-panel__body") {
                    RankList(rows=member_ranks, empty_message="No fleet usage in this period yet.")
                }
            }
            article(class="fe-panel") {
                div(class="fe-panel__head") { h2(class="fe-panel__title") { "By model" } }
                div(class="fe-panel__body") {
                    RankList(rows=model_ranks, empty_message="No fleet usage in this period yet.")
                }
            }
        }
    }
}

fn provider_comparison_rows(view: &AdminFleetView) -> View {
    if view.provider_comparison.is_empty() {
        let empty = view! {
            EmptyState(message="No provider comparison data in this period yet.")
        };
        return view! {
            tr {
                td(class="fe-table__empty", colspan="9") { (empty) }
            }
        };
    }
    let mut rows = Vec::with_capacity(view.provider_comparison.len());
    for row in &view.provider_comparison {
        let model = row.model.clone();
        let provider = row.provider.clone();
        let requests = row.requests.to_string();
        let err_rate = format!("{}%", row.error_rate_percent);
        let avg_ttft = row
            .avg_ttft_ms
            .map(fmt::ttft)
            .unwrap_or_else(|| "—".to_owned());
        let avg_tps = row.avg_tps.map(fmt::tps).unwrap_or_else(|| "—".to_owned());
        let cache_hit = row
            .cache_hit_percent
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "—".to_owned());
        let cost_per_1m = row
            .cost_per_1m_micro_usd
            .map(fmt::cost)
            .unwrap_or_else(|| "—".to_owned());
        let est_cost = fmt::cost(row.cost_micro_usd);
        rows.push(view! {
            tr {
                td(class="fe-mono") { (model) }
                td(class="fe-mono") { (provider) }
                td(class="num") { (requests) }
                td(class="num") { (err_rate) }
                td(class="num") { (avg_ttft) }
                td(class="num") { (avg_tps) }
                td(class="num") { (cache_hit) }
                td(class="num") { (cost_per_1m) }
                td(class="num") { (est_cost) }
            }
        });
    }
    View::from(rows)
}

fn provider_comparison_panel(view: &AdminFleetView) -> View {
    let meta = match view.provider_comparison.len() {
        1 => "1 pair".to_owned(),
        n => format!("{n} pairs"),
    };
    let rows = provider_comparison_rows(view);
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Provider & model comparison" }
                span(class="fe-panel__meta") { (meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap", style="border:0;border-radius:0 0 var(--radius-lg) var(--radius-lg)") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Model" }
                                th { "Provider" }
                                th(class="num") { "Requests" }
                                th(class="num") { "Err %" }
                                th(class="num") { "Avg TTFT" }
                                th(class="num") { "Avg TPS" }
                                th(class="num") { "Cache hit %" }
                                th(class="num") { "$/1M" }
                                th(class="num") { "Est. cost" }
                            }
                        }
                        tbody { (rows) }
                    }
                }
            }
        }
    }
}

fn member_table(rows: View) -> View {
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Per member" }
                span(class="fe-panel__meta") { "data may lag up to 60 seconds" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap", style="border:0;border-radius:0 0 var(--radius-lg) var(--radius-lg)") {
                    table(class="fe-table") {
                        thead {
                            tr {
                                th { "Member" }
                                th(class="num") { "Tokens" }
                                th(class="num") { "Requests" }
                                th(class="num") { "Est. cost" }
                                th(class="num") { "Share" }
                                th(class="fe-table__actions") {
                                    span(class="fe-sr") { "Actions" }
                                }
                            }
                        }
                        tbody { (rows) }
                    }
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
        .map(|row| {
            let label = if row.display_name == row.user_id || row.display_name.is_empty() {
                row.user_id.clone()
            } else if row.email.is_empty() {
                row.display_name.clone()
            } else {
                format!("{} ({})", row.display_name, row.email)
            };
            (label, row.share_percent)
        })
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
    let comparison = provider_comparison_panel(view);
    let rows = member_table(member_rows(view));
    let content = view! {
        (header)
        PeriodPills(active=period, base="/admin/usage")
        (cards)
        (ranks)
        (comparison)
        (rows)
    };
    crate::shell::main_column(content)
}
