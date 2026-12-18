//! The member dashboard page (`L2 dashboard` layout), copying `index.html`.

use ocp_console_usecases::DashboardView;
use sycamore::prelude::*;

use crate::components::{
    ChartKind, ChartSpec, PeriodPills, RankList, RequestTable, StatCard, UPlotChart, uplot_palette,
};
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
    let reset_days = quota.resets_at_unix.saturating_sub(view.to_ms / 1_000) / 86_400;
    if let Some(limit) = quota.cost.limit {
        let percent = quota.cost.percent;
        let value = format!("{percent}%");
        let mut sub = format!(
            "{} / {} cost · resets in {reset_days}d",
            fmt::quota_cost(quota.cost.used),
            fmt::quota_cost(limit),
        );
        if let Some(token_limit) = quota.total.limit {
            sub = format!(
                "{} / {} cost · {} / {} tokens · resets in {reset_days}d",
                fmt::quota_cost(quota.cost.used),
                fmt::quota_cost(limit),
                fmt::tokens(quota.total.used),
                fmt::tokens(token_limit),
            );
        }
        let is_warn = view.quota.blocked;
        return view! {
            StatCard(label="Quota", value=value, meter=percent, warn=is_warn, sub=sub)
        };
    }
    match quota.total.limit {
        Some(limit) => {
            let percent = quota.total.percent;
            let value = format!("{percent}%");
            let is_warn = view.quota.blocked;
            let sub = format!(
                "{} / {} tokens · resets in {reset_days}d",
                fmt::tokens(quota.total.used),
                fmt::tokens(limit),
            );
            view! {
                StatCard(label="Quota", value=value, meter=percent, warn=is_warn, sub=sub)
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
            let amount = fmt::quota_bound(dimension, bound);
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
                td { strong { (label) } }
                td(class="fe-mono") { (summary) }
            }
        });
    }
    if rows.is_empty() {
        return View::new();
    }
    let count_meta = if rows.len() == 1 {
        "1 source".to_owned()
    } else {
        format!("{} sources", rows.len())
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Quota sources" }
                span(class="fe-panel__meta") { (count_meta) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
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
    if !view.quota.quota.has_sources() {
        view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div {
                    div(class="fe-alert__title") { "No quota sources — requests reject until an admin assigns your quota." }
                }
            }
        }
    } else if view.quota.blocked {
        view! {
            div(class="fe-alert fe-alert--err", role="alert") {
                span(class="fe-alert__tag") { "ERROR" }
                div {
                    div(class="fe-alert__title") { "Quota exhausted — requests reject until the month resets. Ask an admin to raise your allocation." }
                }
            }
        }
    } else if view.quota.warn {
        view! {
            div(class="fe-alert fe-alert--warn", role="status") {
                span(class="fe-alert__tag") { "WARN" }
                div {
                    div(class="fe-alert__title") { "Quota above 80% — pace your usage or ask an admin for more." }
                }
            }
        }
    } else {
        View::new()
    }
}

fn dashboard_header() -> View {
    view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Dashboard" }
            div(class="fe-toolbar") {
                a(
                    class="fe-link",
                    href="/tokens",
                    "hx-get"="/tokens",
                    "hx-target"="main",
                    "hx-push-url"="true"
                ) {
                    "Manage tokens →"
                }
            }
        }
    }
}

fn dashboard_chart_spec(
    days: &[ocp_console_usecases::DaySeriesRow],
    model_names: &[String],
) -> ChartSpec {
    let mut labels = model_names.to_vec();
    for day in days {
        for (model, _) in &day.series {
            if !labels.contains(model) {
                labels.push(model.clone());
            }
        }
    }
    let palette = uplot_palette();
    let colors: Vec<String> = (0..labels.len())
        .map(|idx| palette[idx % palette.len()].to_owned())
        .collect();
    let timestamps: Vec<i64> = days
        .iter()
        .map(|day| i64::try_from(day.day_start_ms / 1_000).unwrap_or(0))
        .collect();
    let series: Vec<Vec<Option<f64>>> = labels
        .iter()
        .map(|label| {
            days.iter()
                .map(|day| {
                    let value = day
                        .series
                        .iter()
                        .find(|(model, _)| model == label)
                        .map_or(0, |(_, v)| *v);
                    Some(value as f64)
                })
                .collect()
        })
        .collect();
    ChartSpec {
        kind: ChartKind::StackedBars,
        sync: None,
        labels,
        colors,
        timestamps,
        series,
    }
}

fn chart_section(view: &DashboardView) -> View {
    let model_names: Vec<String> = view.models.iter().map(|row| row.model.clone()).collect();
    let chart = svg::stacked_bars(
        &view.days,
        &model_names,
        "Token usage over the selected period",
    );
    let spec = dashboard_chart_spec(&view.days, &model_names);
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Usage over time" }
                span(class="fe-panel__meta") { "tokens · data may lag up to 60 seconds" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=chart)
            }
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
        section(class="fe-grid fe-grid--2", "aria-label"="Usage breakdowns") {
            article(class="fe-panel") {
                div(class="fe-panel__head") {
                    h2(class="fe-panel__title") { "By model" }
                    span(class="fe-panel__meta") { "top 5 · share" }
                }
                div(class="fe-panel__body") {
                    RankList(rows=models, empty_message="No usage in this period yet.")
                }
            }
            article(class="fe-panel") {
                div(class="fe-panel__head") {
                    h2(class="fe-panel__title") { "By token" }
                    span(class="fe-panel__meta") { "share" }
                }
                div(class="fe-panel__body") {
                    RankList(rows=token_shares, empty_message="No usage in this period yet.")
                }
            }
        }
    }
}

fn recent_panel(view: &DashboardView) -> View {
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Recent requests" }
                a(
                    class="fe-link",
                    href="/requests",
                    "hx-get"="/requests",
                    "hx-target"="main",
                    "hx-push-url"="true"
                ) {
                    "View all →"
                }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                RequestTable(
                    rows=view.recent.clone(),
                    cost_heading="Est. cost",
                    empty_message="No requests yet — create a token and point your agent at the proxy."
                )
            }
        }
    }
}

/// Formats the optional cache-hit subline for the Tokens stat card.
pub(crate) fn tokens_subline(totals: &ocp_console_usecases::Totals) -> Option<String> {
    totals
        .cache_hit_percent
        .map(|percent| format!("cache hit {percent}%"))
}

/// Formats the optional TTFT / TPS subline for the Requests stat card.
pub(crate) fn speed_subline(totals: &ocp_console_usecases::Totals) -> Option<String> {
    match (totals.avg_ttft_ms, totals.avg_tps) {
        (Some(ttft), Some(tps)) => Some(format!(
            "avg TTFT {} · avg {}",
            fmt::ttft(ttft),
            fmt::tps(tps)
        )),
        (Some(ttft), None) => Some(format!("avg TTFT {}", fmt::ttft(ttft))),
        (None, Some(tps)) => Some(format!("avg {}", fmt::tps(tps))),
        (None, None) => None,
    }
}

/// Renders a `StatCard` with an optional subline, omitting `.fe-stat__delta` when `None`.
pub(crate) fn stat_with_opt_sub(label: &'static str, value: String, sub: Option<String>) -> View {
    match sub {
        Some(sub) => view! { StatCard(label=label, value=value, sub=sub) },
        None => view! { StatCard(label=label, value=value) },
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
    let tokens_card = stat_with_opt_sub(
        "Tokens",
        fmt::tokens(view.totals.input_tokens + view.totals.output_tokens),
        tokens_subline(&view.totals),
    );
    let requests_card = stat_with_opt_sub(
        "Requests",
        view.totals.requests.to_string(),
        speed_subline(&view.totals),
    );
    let cost_value = format!("~{}", fmt::cost(view.totals.cost_micro_usd));
    let content = view! {
        (header)
        (banner)
        PeriodPills(active=view.period, base="")
        section(class="fe-stats", "aria-label"="Usage summary") {
            (tokens_card)
            (requests_card)
            StatCard(label="Est. cost", value=cost_value)
            (quota_card)
        }
        (chart)
        (ranks)
        (breakdown)
        (recent)
        div(id="request-drawer") {}
    };
    crate::shell::main_column(content)
}
