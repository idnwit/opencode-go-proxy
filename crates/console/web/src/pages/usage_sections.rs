//! Shared usage-anatomy sections: model filter bar, KPI row, traffic chart,
//! and the per-model breakdown table.
//!
//! `docs/specs/console/04-usage-views.md` unified anatomy rule 1: one screen
//! anatomy serves every usage subject. The member dashboard, the admin
//! member drill-down, and the team screen render these sections from one
//! shape so the screens cannot drift apart; subject-specific panels (quota,
//! token context, members) stay on the individual pages.

use ocp_console_usecases::{ModelRow, Period, Totals, TrafficSeries};
use sycamore::prelude::*;

use crate::components::{
    ChartKind, ChartSpec, EmptyState, PeriodPills, StatCard, UPlotChart, uplot_palette,
};
use crate::fmt;
use crate::pages::dashboard::{speed_subline, stat_with_opt_sub, tokens_subline};
use crate::svg;

/// Everything the shared sections need, extracted from any subject's view.
pub(crate) struct UsageSections {
    /// Base path of the screen for period and filter links.
    pub base_path: String,
    /// Selected period.
    pub period: Period,
    /// Active model filter, when present.
    pub model_filter: Option<String>,
    /// Models observed in the window before filtering.
    pub models_available: Vec<String>,
    /// Headline totals (never model-filtered).
    pub totals: Totals,
    /// Traffic series, already model-filtered.
    pub traffic: TrafficSeries,
    /// Per-model breakdown rows, already model-filtered.
    pub breakdown: Vec<ModelRow>,
}

/// Period pills carrying the model filter forward in `extra_query`.
pub(crate) fn period_pills(sections: &UsageSections) -> View {
    let extra_query = sections
        .model_filter
        .as_ref()
        .map(|model| format!("model={}", crate::url_encode(model)))
        .unwrap_or_default();
    let base = sections.base_path.clone();
    view! {
        PeriodPills(active=sections.period, base=base, extra_query=extra_query)
    }
}

/// The catalog-bounded model filter bar; submits the period forward as a
/// hidden input so a filter change never resets the period.
pub(crate) fn filter_bar(sections: &UsageSections) -> View {
    let action = sections.base_path.clone();
    let period_value = sections.period.as_str();
    let mut options: Vec<View> = vec![{
        let selected = sections.model_filter.is_none();
        view! { option(value="", selected=selected) { "Model: all" } }
    }];
    for model in &sections.models_available {
        let selected = sections.model_filter.as_deref() == Some(model.as_str());
        let attr = model.clone();
        let text = model.clone();
        options.push(view! { option(value=attr, selected=selected) { (text) } });
    }
    if let Some(active) = &sections.model_filter
        && !sections.models_available.contains(active)
    {
        let attr = active.clone();
        let text = active.clone();
        options.push(view! { option(value=attr, selected=true) { (text) } });
    }
    let clear_link: View = if sections.model_filter.is_some() {
        let base = sections.base_path.clone();
        let url = format!("{base}?period={period_value}");
        let href = url.clone();
        view! {
            a(
                class="fe-btn fe-btn--ghost",
                href=href,
                style="text-decoration: none;",
                "hx-get"=url,
                "hx-target"="main",
                "hx-push-url"="true"
            ) { "Clear filters" }
        }
    } else {
        View::new()
    };
    let form_action = action.clone();
    view! {
        form(
            class="fe-filterbar",
            action=form_action,
            method="get",
            "hx-get"=action,
            "hx-trigger"="change",
            "hx-target"="main"
        ) {
            input(r#type="hidden", name="period", value=period_value)
            div(class="fe-field") {
                label(class="fe-label-text", "for"="usage-filter-model") { "Model" }
                select(
                    class="fe-select",
                    id="usage-filter-model",
                    name="model",
                    "aria-label"="Filter by model"
                ) { (options) }
            }
            noscript {
                button(class="fe-btn fe-btn--ghost", r#type="submit") { "Apply" }
            }
            (clear_link)
        }
    }
}

/// Usage KPI cards: requests, tokens in/out, cache-read share, est. cost.
pub(crate) fn kpi_cards(sections: &UsageSections) -> Vec<View> {
    let totals = &sections.totals;
    let tokens_card = stat_with_opt_sub(
        "Tokens in/out",
        format!(
            "{} / {}",
            fmt::tokens(totals.input_tokens),
            fmt::tokens(totals.output_tokens)
        ),
        tokens_subline(totals),
    );
    let requests_card = stat_with_opt_sub(
        "Requests",
        totals.requests.to_string(),
        speed_subline(totals),
    );
    let cache_value = totals
        .cache_hit_percent
        .map(|percent| format!("{percent}%"))
        .unwrap_or_else(|| "—".to_owned());
    let cost_value = format!("~{}", fmt::cost(totals.cost_micro_usd));
    vec![
        tokens_card,
        requests_card,
        view! { StatCard(label="Cache-read share", value=cache_value, sub="of prompt input") },
        view! { StatCard(label="Est. cost", value=cost_value) },
    ]
}

fn chart_spec(traffic: &TrafficSeries) -> ChartSpec {
    let palette = uplot_palette();
    let colors: Vec<String> = (0..traffic.labels.len())
        .map(|idx| palette[idx % palette.len()].to_owned())
        .collect();
    // Absent buckets mean zero observed usage in a continuous additive
    // counter grid, so gaps render as zero-height bars rather than holes.
    let series: Vec<Vec<Option<f64>>> = traffic
        .series
        .iter()
        .map(|values| {
            values
                .iter()
                .map(|value| Some(value.unwrap_or(0.0)))
                .collect()
        })
        .collect();
    ChartSpec {
        kind: ChartKind::StackedBars,
        sync: None,
        labels: traffic.labels.clone(),
        colors,
        timestamps: traffic.timestamps.clone(),
        series,
    }
}

fn fallback_rows(traffic: &TrafficSeries) -> Vec<ocp_console_usecases::DaySeriesRow> {
    traffic
        .timestamps
        .iter()
        .enumerate()
        .map(|(index, ts)| {
            let series: Vec<(String, u64)> = traffic
                .labels
                .iter()
                .enumerate()
                .map(|(series_index, model)| {
                    let value = traffic.series[series_index][index].unwrap_or(0.0) as u64;
                    (model.clone(), value)
                })
                .collect();
            ocp_console_usecases::DaySeriesRow {
                day_start_ms: (*ts).max(0) as u64 * 1_000,
                total: series.iter().map(|(_, value)| *value).sum(),
                series,
            }
        })
        .collect()
}

/// Traffic-over-time stacked bars at the ladder-selected resolution.
pub(crate) fn traffic_panel(sections: &UsageSections) -> View {
    let rows = fallback_rows(&sections.traffic);
    let fallback = svg::stacked_bars(
        &rows,
        &sections.traffic.labels,
        "Token usage over the selected period, stacked by model",
    );
    let spec = chart_spec(&sections.traffic);
    let meta = format!(
        "tokens · {}s buckets · data may lag up to 60 seconds",
        sections.traffic.bucket_secs
    );
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Usage over time" }
                span(class="fe-panel__meta") { (meta) }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
            }
        }
    }
}

fn breakdown_row(row: &ModelRow) -> View {
    let model = row.model.clone();
    let requests = row.requests.to_string();
    let inout = format!(
        "{} / {}",
        fmt::tokens(row.input_tokens),
        fmt::tokens(row.output_tokens)
    );
    let cache = match row.cache_hit_percent {
        Some(percent) => format!("{} ({percent}%)", fmt::tokens(row.cache_read_tokens)),
        None => "—".to_owned(),
    };
    let cost = format!("~{}", fmt::cost(row.cost_micro_usd));
    let share = format!("{}%", row.share_percent);
    view! {
        tr {
            td(class="fe-mono") { (model) }
            td(class="num") { (requests) }
            td(class="num") { (inout) }
            td(class="num") { (cache) }
            td(class="num") { (cost) }
            td(class="num") { (share) }
        }
    }
}

/// The per-model breakdown table: requests, tokens in/out, cache-read tokens
/// with hit share, est. cost, share of total (`04-usage-views.md` unified
/// anatomy rule 1).
pub(crate) fn breakdown_panel(sections: &UsageSections) -> View {
    let body: View = if sections.breakdown.is_empty() {
        let empty = view! {
            EmptyState(message="No usage in the selected period.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="6") { (empty) }
            }
        }
    } else {
        let rendered: Vec<View> = sections.breakdown.iter().map(breakdown_row).collect();
        View::from(rendered)
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "By model" }
                span(class="fe-panel__meta") { "cache hit share in parentheses" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Model" }
                            th(class="num") { "Requests" }
                            th(class="num") { "Tokens in/out" }
                            th(class="num") { "Cache read" }
                            th(class="num") { "Est. cost" }
                            th(class="num") { "Share" }
                        } }
                        tbody { (body) }
                    }
                }
            }
        }
    }
}
