//! The request-history page (`L3 table-page` + drawer), copying `requests.html`.

mod drawer;
mod filters;
mod trace_dialog;

use ocp_console_usecases::{HistoryPage, RequestFilters, RequestRow};
use sycamore::prelude::*;

use crate::components::{
    ChartKind, ChartSpec, RequestRowView, RequestTable, UPlotChart, uplot_palette,
};
use crate::{ssr, svg};
use filters::{filter_bar, filter_query};

pub(crate) use drawer::drawer;
pub(crate) use filters::canonical_url;

/// Renders one history row copying the sample cell order.
pub(crate) fn row_html(row: &RequestRow) -> String {
    let row = row.clone();
    ssr::render(move || {
        view! {
            RequestRowView(row=row)
        }
    })
}

fn histogram_chart_spec(page: &HistoryPage, bucket_counts: &[u64]) -> ChartSpec {
    let count = bucket_counts.len().min(60);
    let end_s = page
        .rows
        .first()
        .and_then(|row| i64::try_from(row.timestamp_ms / 60_000 * 60).ok())
        .unwrap_or(3_600)
        .max(i64::try_from(count).unwrap_or(0) * 60);
    let timestamps: Vec<i64> = (0..count)
        .map(|i| end_s - i64::try_from(count - 1 - i).unwrap_or(0) * 60)
        .collect();
    let values: Vec<Option<f64>> = bucket_counts
        .iter()
        .take(count)
        .map(|&v| Some(v as f64))
        .collect();
    let accent = uplot_palette()[4].to_owned();
    ChartSpec {
        kind: ChartKind::Bars,
        sync: None,
        labels: vec!["Requests".to_owned()],
        colors: vec![accent],
        timestamps,
        series: vec![values],
    }
}

/// Renders the full `<main>` fragment for the requests page.
pub(crate) fn render(page: &HistoryPage, filters: &RequestFilters, bucket_counts: &[u64]) -> View {
    let filters_view = filter_bar(page, filters);
    let histogram = svg::histogram(bucket_counts);
    let hist_spec = histogram_chart_spec(page, bucket_counts);
    let footer = match &page.next_cursor {
        Some(cursor) => {
            let url = format!("/requests?cursor={}{}", cursor, filter_query(filters));
            let range_label = format!("Showing {} requests", page.rows.len());
            let footer = view! {
                div(class="fe-pager fe-pager--footer") {
                    span(class="fe-pager__range") { (range_label) }
                    button(
                        class="fe-btn fe-btn--ghost fe-btn--sm",
                        r#type="button",
                        "hx-get"=url,
                        "hx-target"="tbody",
                        "hx-swap"="beforeend"
                    ) { "Load more" }
                }
            };
            footer
        }
        None => View::new(),
    };
    let row_count_label = match page.rows.len() {
        1 => "1 row".to_owned(),
        n => format!("{n} rows"),
    };
    let empty_message = if *filters == RequestFilters::default() {
        "No requests yet — requests appear after your agent calls the proxy."
    } else {
        "No requests match these filters. Clear or adjust them to see more."
    };
    let content = view! {
        header(class="fe-pagehead") {
            h1(class="fe-pagehead__title") { "Requests" }
        }
        (filters_view)
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Request activity" }
                span(class="fe-panel__meta") { "last 60m · per minute" }
            }
            div(class="fe-panel__body") {
                UPlotChart(spec=hist_spec, fallback=histogram)
            }
        }
        section(class="fe-panel") {
            div(class="fe-panel__head") {
                h2(class="fe-panel__title") { "Request log" }
                span(class="fe-panel__meta") { (format!("{row_count_label} · 1,000-entry in-memory buffer")) }
            }
            div(class="fe-panel__body fe-panel__body--flush") {
                RequestTable(
                    rows=page.rows.clone(),
                    cost_heading="Cost",
                    empty_message=empty_message
                )
            }
            (footer)
        }
        div(id="request-drawer") {}
    };
    crate::shell::main_column(content)
}
