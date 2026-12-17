//! The member dashboard page (`L2 dashboard` layout), copying `index.html`.

use ocp_console_usecases::DashboardView;
use ocp_kernel_quota::QuotaBound;
use sycamore::prelude::*;

use crate::components::{PeriodPills, RankList, RequestTable, StatCard};
use crate::fmt;
use crate::svg;

/// Renders the quota meter card content for one progress.
fn quota_meter_card(view: &DashboardView) -> View {
    let quota = &view.quota;
    if !quota.quota.has_sources() {
        return view! {
            StatCard(
                label="Quota",
                value="blocked",
                warn=true,
                sub="no quota sources — ask an admin"
            )
        };
    }
    match quota.total.limit {
        Some(limit) => {
            let percent = quota.total.percent;
            let reset_days = quota.resets_at_unix.saturating_sub(view.to_ms / 1_000) / 86_400;
            let value = format!("{percent}%");
            let sub = format!(
                "{} / {} tokens · resets in {reset_days}d",
                fmt::tokens(quota.total.used),
                fmt::tokens(limit),
            );
            view! {
                StatCard(label="Quota", value=value, meter=percent, sub=sub)
            }
        }
        None => view! {
            StatCard(label="Quota", value="unlimited", sub="no finite cap")
        },
    }
}

fn quota_breakdown(view: &DashboardView) -> View {
    let mut rows = Vec::new();
    for source in &view.quota.sources {
        let mut parts = Vec::new();
        for (dimension, bound) in source.policy.iter() {
            let amount = match bound {
                QuotaBound::Finite(amount) => fmt::tokens(*amount),
                QuotaBound::Unlimited => "unlimited".to_owned(),
            };
            parts.push(format!("{} {}", dimension_label(dimension), amount));
        }
        let summary = if parts.is_empty() {
            "empty policy".to_owned()
        } else {
            parts.join(" · ")
        };
        let label = source.label.clone();
        rows.push(view! {
            tr {
                td(class="member-cell") { strong { (label) } }
                td(class="mono") { (summary) }
            }
        });
    }
    if rows.is_empty() {
        return View::new();
    }
    view! {
        section(class="panel table-panel") {
            div(class="panel-header") { h2(class="panel-title") { "Quota sources" } }
            div(class="table-scroll") {
                table(class="data-table") {
                    thead { tr {
                        th { "Source" }
                        th { "Allocation per month" }
                    } }
                    tbody { (rows) }
                }
            }
        }
    }
}

/// Compact one-line label for a quota dimension.
pub(crate) fn dimension_label(dimension: &ocp_kernel_quota::Dimension) -> String {
    use ocp_kernel_quota::Dimension;
    match dimension {
        Dimension::TokensTotal => "total".to_owned(),
        Dimension::TokensModel(model) => format!("{} tokens", model.as_str()),
        Dimension::CostTotal => "cost".to_owned(),
        Dimension::CostModel(model) => format!("{} cost", model.as_str()),
    }
}

fn quota_banner(view: &DashboardView) -> View {
    if view.quota.blocked {
        view! {
            div(class="banner err") {
                "Quota exhausted — requests reject until the month resets. Ask an admin to raise your allocation."
            }
        }
    } else if view.quota.warn {
        view! {
            div(class="banner warn") {
                "Quota above 80% — pace your usage or ask an admin for more."
            }
        }
    } else {
        View::new()
    }
}

fn dashboard_header() -> View {
    view! {
        header(class="title-row") {
            h1 { "Dashboard" }
            a(class="view-all", href="/tokens", "hx-get"="/tokens", "hx-target"="main") {
                "Manage tokens →"
            }
        }
    }
}

fn chart_section(view: &DashboardView) -> View {
    let model_names: Vec<String> = view.models.iter().map(|row| row.model.clone()).collect();
    let chart = svg::stacked_bars(
        &view.days,
        &model_names,
        "Token usage over the selected period",
    );
    view! {
        section(class="panel chart-wrap") {
            div(class="panel-header") {
                h2(class="panel-title") { "Usage over time" }
                span(class="chart-note mono") { "tokens · data may lag a few seconds" }
            }
            div(class="panel-body") { (chart) }
        }
    }
}

fn rank_grid(view: &DashboardView) -> View {
    let models: Vec<(String, u8)> = view
        .models
        .iter()
        .take(5)
        .map(|row| (row.model.clone(), row.share_percent))
        .collect();
    let token_shares = view.token_shares.clone();
    view! {
        section(class="rank-grid", "aria-label"="Usage breakdowns") {
            article(class="panel") {
                div(class="panel-header") { h2(class="panel-title") { "By model" } }
                div(class="panel-body") {
                    RankList(rows=models, empty_message="No usage in this period yet.")
                }
            }
            article(class="panel") {
                div(class="panel-header") { h2(class="panel-title") { "By token" } }
                div(class="panel-body") {
                    RankList(rows=token_shares, empty_message="No usage in this period yet.")
                }
            }
        }
    }
}

fn recent_panel(view: &DashboardView) -> View {
    view! {
        section(class="panel table-panel") {
            div(class="panel-header") {
                h2(class="panel-title") { "Recent requests" }
                a(class="view-all", href="/requests", "hx-get"="/requests", "hx-target"="main") {
                    "View all →"
                }
            }
            RequestTable(
                rows=view.recent.clone(),
                cost_heading="Est. cost",
                empty_message="No requests yet — create a token and point your agent at the proxy."
            )
        }
    }
}

/// Renders the full `<main>` fragment for the dashboard.
pub(crate) fn render(view: &DashboardView) -> View {
    let header = dashboard_header();
    let banner = quota_banner(view);
    let quota_card = quota_meter_card(view);
    let breakdown = quota_breakdown(view);
    let chart = chart_section(view);
    let ranks = rank_grid(view);
    let recent = recent_panel(view);
    let tokens_value = fmt::tokens(view.totals.input_tokens + view.totals.output_tokens);
    let requests_value = view.totals.requests.to_string();
    let cost_value = format!("~{}", fmt::cost(view.totals.cost_micro_usd));
    let content = view! {
        (header)
        (banner)
        PeriodPills(active=view.period, base="")
        section(class="kpi-row", "aria-label"="Usage summary") {
            StatCard(label="Tokens", value=tokens_value)
            StatCard(label="Requests", value=requests_value)
            StatCard(label="Est. cost", value=cost_value)
            (quota_card)
        }
        (chart)
        (ranks)
        (breakdown)
        (recent)
    };
    crate::shell::main_column(content)
}
