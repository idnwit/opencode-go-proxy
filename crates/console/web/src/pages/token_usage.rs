//! The downstream-token usage detail page (`/tokens/{id}`).
//!
//! `docs/specs/console/04-usage-views.md` unified anatomy: subject header,
//! model filter, KPI row, traffic over time, model breakdown, the
//! token-specific context panel, and recent requests. Rule 4: quota progress
//! is deliberately absent — quota belongs to the member, not the credential;
//! the context panel instead shows the token's share of the owner's usage.

use ocp_console_usecases::{DaySeriesRow, TokenUsageView};
use sycamore::prelude::*;

use crate::components::{
    ChartKind, ChartSpec, EmptyState, PeriodPills, PillTone, RequestTable, StatCard, StatusPill,
    UPlotChart, uplot_palette,
};
use crate::fmt;
use crate::pages::dashboard::{speed_subline, stat_with_opt_sub, tokens_subline};
use crate::svg;

fn kind_badge() -> View {
    view! { span(class="fe-badge fe-badge--info") { "token" } }
}

fn header(view: &TokenUsageView) -> View {
    let name = view.token_name.clone();
    let masked = view.masked.clone();
    view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") {
                (name)
                " "
                (kind_badge())
            }
            div(class="fe-toolbar") {
                span(class="fe-mono fe-muted") { (masked) }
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

/// Base path of this screen for filter and period links.
fn base_path(view: &TokenUsageView) -> String {
    format!("/tokens/{}", view.token_id)
}

fn model_filter_bar(view: &TokenUsageView) -> View {
    let action = base_path(view);
    let period_value = view.period.as_str();
    let mut options: Vec<View> = vec![{
        let selected = view.model_filter.is_none();
        view! { option(value="", selected=selected) { "Model: all" } }
    }];
    for model in &view.models_available {
        let selected = view.model_filter.as_deref() == Some(model.as_str());
        let attr = model.clone();
        let text = model.clone();
        options.push(view! { option(value=attr, selected=selected) { (text) } });
    }
    if let Some(active) = &view.model_filter
        && !view.models_available.contains(active)
    {
        let attr = active.clone();
        let text = active.clone();
        options.push(view! { option(value=attr, selected=true) { (text) } });
    }
    let clear_link: View = if view.model_filter.is_some() {
        let base = base_path(view);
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
                label(class="fe-label-text", "for"="token-usage-filter-model") { "Model" }
                select(
                    class="fe-select",
                    id="token-usage-filter-model",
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

fn kpi_row(view: &TokenUsageView) -> View {
    let tokens_card = stat_with_opt_sub(
        "Tokens in/out",
        format!(
            "{} / {}",
            fmt::tokens(view.totals.input_tokens),
            fmt::tokens(view.totals.output_tokens)
        ),
        tokens_subline(&view.totals),
    );
    let requests_card = stat_with_opt_sub(
        "Requests",
        view.totals.requests.to_string(),
        speed_subline(&view.totals),
    );
    let cache_value = view
        .totals
        .cache_hit_percent
        .map(|percent| format!("{percent}%"))
        .unwrap_or_else(|| "—".to_owned());
    let cost_value = format!("~{}", fmt::cost(view.totals.cost_micro_usd));
    view! {
        section(class="fe-stats", "aria-label"="Token usage summary") {
            (requests_card)
            (tokens_card)
            StatCard(label="Cache-read share", value=cache_value, sub="of prompt input")
            StatCard(label="Est. cost", value=cost_value)
        }
    }
}

fn chart_spec(view: &TokenUsageView) -> ChartSpec {
    let palette = uplot_palette();
    let colors: Vec<String> = (0..view.traffic.labels.len())
        .map(|idx| palette[idx % palette.len()].to_owned())
        .collect();
    // Absent buckets mean zero observed requests in a continuous additive
    // counter grid, so gaps render as zero-height bars rather than holes.
    let series: Vec<Vec<Option<f64>>> = view
        .traffic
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
        labels: view.traffic.labels.clone(),
        colors,
        timestamps: view.traffic.timestamps.clone(),
        series,
    }
}

fn fallback_rows(view: &TokenUsageView) -> Vec<DaySeriesRow> {
    view.traffic
        .timestamps
        .iter()
        .enumerate()
        .map(|(index, ts)| {
            let series: Vec<(String, u64)> = view
                .traffic
                .labels
                .iter()
                .enumerate()
                .map(|(series_index, model)| {
                    let value = view.traffic.series[series_index][index].unwrap_or(0.0) as u64;
                    (model.clone(), value)
                })
                .collect();
            DaySeriesRow {
                day_start_ms: (*ts).max(0) as u64 * 1_000,
                total: series.iter().map(|(_, value)| *value).sum(),
                series,
            }
        })
        .collect()
}

fn traffic_panel(view: &TokenUsageView) -> View {
    let rows = fallback_rows(view);
    let fallback = svg::stacked_bars(
        &rows,
        &view.traffic.labels,
        "Requests over the selected period, stacked by model",
    );
    let spec = chart_spec(view);
    let meta = format!(
        "requests · {}s buckets · data may lag up to 60 seconds",
        view.traffic.bucket_secs
    );
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Traffic over time" }
                span(class="fe-panel__meta") { (meta) }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
            }
        }
    }
}

fn breakdown_panel(view: &TokenUsageView) -> View {
    let body: View = if view.breakdown.is_empty() {
        let empty = view! {
            EmptyState(message="No usage for this token in the selected period.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="6") { (empty) }
            }
        }
    } else {
        let rendered: Vec<View> = view
            .breakdown
            .iter()
            .map(|row| {
                let model = row.model.clone();
                let requests = row.requests.to_string();
                let share = format!("{}%", row.share_percent);
                view! {
                    tr {
                        td(class="fe-mono") { (model) }
                        td(class="num") { (requests) }
                        td(class="num") { (share) }
                        td(class="num fe-muted") { "—" }
                        td(class="num fe-muted") { "—" }
                        td(class="num fe-muted") { "—" }
                    }
                }
            })
            .collect();
        View::from(rendered)
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "By model" }
                span(class="fe-panel__meta") { "request counts per model" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Model" }
                            th(class="num") { "Requests" }
                            th(class="num") { "Share" }
                            th(class="num") { "Tokens in/out" }
                            th(class="num") { "Cache read" }
                            th(class="num") { "Est. cost" }
                        } }
                        tbody { (body) }
                    }
                }
                p(class="fe-help", style="margin:var(--space-3) var(--space-4)") {
                    "Per-model token, cache, and cost split for one token is not queryable yet — "
                    "usage rollups carry the dimensions but the query contract cannot group key × model. "
                    "Token-wide totals are in the summary above."
                }
            }
        }
    }
}

fn context_panel(view: &TokenUsageView) -> View {
    let owner = if view.owner_label == "you" {
        "you".to_owned()
    } else {
        format!("{} (member)", view.owner_label)
    };
    let created = fmt::date(view.created_at_unix);
    let last_used = view
        .last_used_at_unix
        .map(fmt::date)
        .unwrap_or_else(|| "never".to_owned());
    let status = if view.active {
        view! { StatusPill(tone=PillTone::Ok, label="active") }
    } else {
        view! { StatusPill(tone=PillTone::Dim, label="revoked") }
    };
    let trace = if view.trace_enabled {
        view! { StatusPill(tone=PillTone::Warn, label="trace on") }
    } else {
        view! { StatusPill(tone=PillTone::Dim, label="trace off") }
    };
    let share: View = match view.share_of_owner_percent {
        Some(percent) => {
            let style = format!("--value:{percent}%");
            let text = format!("{percent}%");
            view! {
                div(class="fe-meter", "data-level"="ok") {
                    div(class="fe-meter__row") {
                        span { "of your usage this period" }
                        span { (text) }
                    }
                    div(class="fe-meter__track") {
                        div(class="fe-meter__fill", style=style) {}
                    }
                }
            }
        }
        None => view! {
            span(class="fe-muted") { "— no owner usage in this period" }
        },
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Token context" }
                span(class="fe-panel__meta") { "no quota here — quota belongs to the member" }
            }
            div(class="fe-panel__body") {
                dl(class="fe-kv") {
                    dt { "owner" } dd { (owner) }
                    dt { "created" } dd(class="mono") { (created) }
                    dt { "last used" } dd(class="mono") { (last_used) }
                    dt { "status" } dd { (status) " " (trace) }
                    dt { "share of owner usage" } dd { (share) }
                }
            }
        }
    }
}

fn recent_panel(view: &TokenUsageView) -> View {
    let all_url = format!("/requests?token={}", crate::url_encode(&view.token_id));
    let all_href = all_url.clone();
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Recent requests" }
                a(
                    class="fe-link",
                    href=all_href,
                    "hx-get"=all_url,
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
                    empty_message="No live requests for this token — the ring buffer holds the newest 1000 only."
                )
            }
        }
    }
}

/// Renders the full `<main>` fragment for the token usage detail page.
pub(crate) fn render(view: &TokenUsageView) -> View {
    let base = base_path(view);
    let extra_query = view
        .model_filter
        .as_ref()
        .map(|model| format!("model={}", crate::url_encode(model)))
        .unwrap_or_default();
    let header = header(view);
    let filters = model_filter_bar(view);
    let kpis = kpi_row(view);
    let traffic = traffic_panel(view);
    let breakdown = breakdown_panel(view);
    let context = context_panel(view);
    let recent = recent_panel(view);
    let content = view! {
        (header)
        PeriodPills(active=view.period, base=base, extra_query=extra_query)
        (filters)
        (kpis)
        (traffic)
        (breakdown)
        (context)
        (recent)
        div(id="request-drawer") {}
    };
    crate::shell::main_column(content)
}
