//! Traffic, model, error, and latency panels.

use ocp_console_usecases::PoolKeyUsageView;
use sycamore::prelude::*;

use crate::components::{ChartKind, EmptyState, UPlotChart};
use crate::pages::pool_key_charts::{bars_fallback, chart_spec, lines_fallback};

pub(super) fn traffic_panel(view: &PoolKeyUsageView) -> View {
    let spec = chart_spec(&view.traffic, ChartKind::StackedBars);
    let fallback = bars_fallback(
        &view.traffic,
        "requests",
        "Upstream requests per bucket stacked by model",
    );
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Traffic over time" }
                span(class="fe-panel__meta") { "requests · data may lag up to one sync round" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
                p(class="fe-help") {
                    "Per-key token counts are not metered — the ops axis counts requests only, so the requests/tokens toggle of the shared anatomy has nothing honest to switch to here."
                }
            }
        }
    }
}

/// Catalog panel: the key's supported models with provider pricing
/// (`docs/specs/core/08-provider-routing.md` priced-model catalog). Rates
/// render as exact decimal lexemes per million tokens; split rates show
/// peak with the off-peak rate parenthesized, never summed or averaged.
pub(super) fn models_panel(view: &PoolKeyUsageView) -> View {
    let rate = |rate: Option<&ocp_upstream_contract::PriceRate>| -> String {
        match rate {
            Some(rate) => match rate.offpeak() {
                Some(offpeak) => format!("${} peak · ${} off-peak", rate.peak(), offpeak),
                None => format!("${}", rate.peak()),
            },
            None => "—".to_owned(),
        }
    };
    let mut rows = Vec::with_capacity(view.priced_models.len());
    for model in &view.priced_models {
        let pricing = model.pricing();
        let input = rate(pricing.and_then(|p| p.input.as_ref()));
        let cache_read = rate(pricing.and_then(|p| p.cache_read.as_ref()));
        let output = rate(pricing.and_then(|p| p.output.as_ref()));
        let id = model.id().to_owned();
        let name = model
            .name()
            .map(|name| format!(" {name}"))
            .unwrap_or_default();
        rows.push((id, name, input, cache_read, output));
    }
    let rows: Vec<View> = rows
        .into_iter()
        .map(|(id, name, input, cache_read, output)| {
            view! {
                tr {
                    td {
                        strong { (id) }
                        span(class="fe-help") { (name) }
                    }
                    td(class="num") { (input) }
                    td(class="num") { (cache_read) }
                    td(class="num") { (output) }
                }
            }
        })
        .collect();
    let empty_rows = rows.is_empty();
    let rows = View::from(rows);
    let body = if empty_rows {
        let empty = view! {
            EmptyState(message="No catalog entries reported for this key yet — they appear after the first successful catalog poll.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="4") { (empty) }
            }
        }
    } else {
        rows
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Supported models" }
                span(class="fe-panel__meta") { "USD per million tokens · provider catalog" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Model" }
                            th(class="num") { "Input" }
                            th(class="num") { "Cache read" }
                            th(class="num") { "Output" }
                        } }
                        tbody { (body) }
                    }
                }
            }
        }
    }
}

pub(super) fn breakdown_panel(view: &PoolKeyUsageView) -> View {
    let mut rows = Vec::with_capacity(view.model_rows.len());
    for row in &view.model_rows {
        let model = row.model.clone();
        let requests = row.requests.to_string();
        let five_xx = row.upstream_5xx.to_string();
        let share = format!("{}%", row.share_percent);
        rows.push(view! {
            tr {
                td { strong { (model) } }
                td(class="num") { (requests) }
                td(class="num") { (five_xx) }
                td(class="num") { (share) }
            }
        });
    }
    let body = if rows.is_empty() {
        let empty = view! {
            EmptyState(message="No upstream traffic for this key in the selected period.")
        };
        view! {
            tr {
                td(class="fe-table__empty", colspan="4") { (empty) }
            }
        }
    } else {
        View::from(rows)
    };
    view! {
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Model breakdown" }
                span(class="fe-panel__meta") { "requests · upstream 5xx · share" }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                div(class="fe-table-wrap") {
                    table(class="fe-table") {
                        thead { tr {
                            th { "Model" }
                            th(class="num") { "Requests" }
                            th(class="num") { "Upstream 5xx" }
                            th(class="num") { "Share" }
                        } }
                        tbody { (body) }
                    }
                }
            }
        }
    }
}

pub(super) fn errors_panel(view: &PoolKeyUsageView) -> View {
    let spec = chart_spec(&view.errors_by_class, ChartKind::StackedBars);
    let fallback = bars_fallback(
        &view.errors_by_class,
        "errors",
        "Upstream errors per bucket stacked by error class",
    );
    view! {
        article(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Errors by class" }
                span(class="fe-panel__meta") { "key-level" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
                p(class="fe-help") {
                    "Rate-limit and credential errors are key-level properties: this chart does not respond to the model filter."
                }
            }
        }
    }
}

pub(super) fn ttft_panel(view: &PoolKeyUsageView) -> View {
    let spec = chart_spec(&view.ttft, ChartKind::Line);
    let fallback = lines_fallback(
        &view.ttft,
        "ms",
        "Time-to-first-byte quantiles against the pooled provider reference",
    );
    view! {
        article(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "TTFT quantiles" }
                span(class="fe-panel__meta") { "key p50/p95 · pooled provider p50" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=spec, fallback=fallback)
                p(class="fe-help") {
                    "The pool reference merges histograms across every key of the same provider before estimating, so it is the true pooled quantile rather than a median of medians."
                }
            }
        }
    }
}
