//! The request-history page (`L3 table-page` + drawer), copying `requests.html`.

use ocp_console_usecases::{HistoryPage, RequestFilters, RequestRow};
use ocp_kernel_metering::UsageStatus;
use sycamore::prelude::*;

use crate::components::{
    ChartKind, ChartSpec, RequestRowView, RequestStatusPill, RequestTable, UPlotChart, bare_marker,
    uplot_palette,
};
use crate::fmt;
use crate::ssr;
use crate::svg;

/// Renders one history row copying the sample cell order.
pub(crate) fn row_html(row: &RequestRow) -> String {
    let row = row.clone();
    ssr::render(move || {
        view! {
            RequestRowView(row=row)
        }
    })
}

fn option(value: &str, label: &str, selected: bool) -> View {
    let value = value.to_owned();
    let label = label.to_owned();
    view! {
        option(value=value, selected=selected) { (label) }
    }
}

fn token_options(page: &HistoryPage, filters: &RequestFilters) -> Vec<View> {
    std::iter::once(option("", "Token: all", filters.token.is_none()))
        .chain(
            page.tokens
                .iter()
                .map(|(id, name)| option(id, name, filters.token.as_deref() == Some(id.as_str()))),
        )
        .collect()
}

fn model_options(page: &HistoryPage, filters: &RequestFilters) -> Vec<View> {
    let mut options: Vec<View> = vec![option("", "Model: all", filters.model.is_none())];
    for model in &page.models {
        options.push(option(
            model,
            model,
            filters.model.as_deref() == Some(model.as_str()),
        ));
    }
    // An active model filter outside the scanned rows still renders as a
    // selected option; otherwise the select would silently drop the filter
    // the URL carries.
    if let Some(active) = &filters.model
        && !page.models.contains(active)
    {
        options.push(option(active, active, true));
    }
    options
}

fn status_value(status: Option<UsageStatus>) -> &'static str {
    match status {
        Some(UsageStatus::Completed) => "200",
        Some(UsageStatus::Incomplete) => "incomplete",
        Some(UsageStatus::Failed) => "500",
        None => "",
    }
}

fn status_options(filters: &RequestFilters) -> Vec<View> {
    let active = status_value(filters.status);
    vec![
        option("", "Status: all", active.is_empty()),
        option("200", "200", active == "200"),
        option("incomplete", "incomplete", active == "incomplete"),
        option("500", "500", active == "500"),
    ]
}

fn date_bounds(filters: &RequestFilters) -> (String, String) {
    // The `to` bound is stored exclusive one day past the picked date, so
    // the input renders the day before the stored midnight.
    let from = filters
        .from_ms
        .map(fmt::date_input_value)
        .unwrap_or_default();
    let to = filters
        .to_ms
        .map(|ms| fmt::date_input_value(ms.saturating_sub(86_400_000)))
        .unwrap_or_default();
    (from, to)
}

fn filter_bar(page: &HistoryPage, filters: &RequestFilters) -> View {
    let token_options = token_options(page, filters);
    let model_options = model_options(page, filters);
    let status_options = status_options(filters);
    let (from_value, to_value) = date_bounds(filters);
    let clear_link: View = if *filters == RequestFilters::default() {
        View::new()
    } else {
        view! {
            a(
                class="fe-btn fe-btn--ghost",
                href="/requests",
                style="text-decoration: none;",
                "hx-get"="/requests",
                "hx-target"="main",
                "hx-push-url"="true"
            ) { "Clear filters" }
        }
    };
    // One real form carries every filter control: a change anywhere submits
    // the full state, so filters combine instead of resetting each other.
    // htmx swaps `main`; the handler returns the canonical URL without empty
    // parameters via `HX-Push-Url`. Without JavaScript the same form performs
    // plain GET navigation.
    view! {
        form(
            class="fe-filterbar",
            action="/requests",
            method="get",
            "hx-get"="/requests",
            "hx-trigger"="change",
            "hx-target"="main"
        ) {
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-token") { "Token" }
                select(
                    class="fe-select",
                    id="filter-token",
                    name="token",
                    "aria-label"="Filter by token"
                ) { (token_options) }
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-model") { "Model" }
                select(
                    class="fe-select",
                    id="filter-model",
                    name="model",
                    "aria-label"="Filter by model"
                ) { (model_options) }
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-status") { "Status" }
                select(
                    class="fe-select",
                    id="filter-status",
                    name="status",
                    "aria-label"="Filter by status"
                ) { (status_options) }
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-from") { "From" }
                input(
                    class="fe-input",
                    id="filter-from",
                    r#type="date",
                    name="from",
                    value=from_value,
                    "aria-label"="Filter from date"
                )
            }
            div(class="fe-field") {
                label(class="fe-label-text", "for"="filter-to") { "To" }
                input(
                    class="fe-input",
                    id="filter-to",
                    r#type="date",
                    name="to",
                    value=to_value,
                    "aria-label"="Filter to date"
                )
            }
            span(class="fe-spacer") {}
            div(class="fe-row", style="align-self: flex-end; min-height: var(--control-md);") {
                (clear_link)
                span(class="fe-help") { "filters persist in URL" }
            }
        }
    }
}

/// Builds the clean canonical `/requests` URL, omitting empty filter values.
/// Returned to htmx via `HX-Push-Url` so the address bar never shows clutter.
pub(crate) fn canonical_url(filters: &RequestFilters) -> String {
    let mut parts = Vec::new();
    if let Some(token) = &filters.token {
        parts.push(format!("token={}", crate::url_encode(token)));
    }
    if let Some(model) = &filters.model {
        parts.push(format!("model={}", crate::url_encode(model)));
    }
    if let Some(status) = filters.status {
        parts.push(format!("status={}", status_value(Some(status))));
    }
    if let Some(from) = filters.from_ms {
        parts.push(format!("from={}", fmt::date_input_value(from)));
    }
    if let Some(to) = filters.to_ms {
        parts.push(format!(
            "to={}",
            fmt::date_input_value(to.saturating_sub(86_400_000))
        ));
    }
    if parts.is_empty() {
        "/requests".to_owned()
    } else {
        format!("/requests?{}", parts.join("&"))
    }
}

/// Serializes the active filters as query parameters for the load-more link,
/// so pagination never silently drops filter state. Date bounds round-trip
/// as exact unix-ms values, which the handler accepts alongside date input.
fn filter_query(filters: &RequestFilters) -> String {
    let mut parts = Vec::new();
    if let Some(model) = &filters.model {
        parts.push(format!("model={}", crate::url_encode(model)));
    }
    if let Some(status) = filters.status {
        parts.push(format!("status={}", status_value(Some(status))));
    }
    if let Some(token) = &filters.token {
        parts.push(format!("token={}", crate::url_encode(token)));
    }
    if let Some(from) = filters.from_ms {
        parts.push(format!("from={from}"));
    }
    if let Some(to) = filters.to_ms {
        parts.push(format!("to={to}"));
    }
    if parts.is_empty() {
        String::new()
    } else {
        format!("&{}", parts.join("&"))
    }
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

fn detail_row(label: &'static str, value: String) -> View {
    view! {
        dt { (label) }
        dd(class="mono") { (value) }
    }
}

fn drawer_header() -> View {
    let close_attrs = bare_marker("data-close-dialog");
    view! {
        header(class="fe-drawer__head") {
            h2(class="fe-panel__title") { "Request detail" }
            button(
                class="fe-close",
                r#type="button",
                "aria-label"="Close request detail",
                ..close_attrs
            ) { "×" }
        }
    }
}

fn drawer_id_row(id: &str) -> View {
    let id_text = id.to_owned();
    let id_attr = id.to_owned();
    view! {
        dt { "request id" }
        dd(class="fe-row mono") {
            span(class="fe-mono") { (id_text) }
            button(
                class="fe-copy",
                r#type="button",
                "data-copy"=id_attr,
                "aria-label"="Copy request id"
            ) { "copy" }
        }
    }
}

fn drawer_metrics(row: &RequestRow) -> View {
    let latency = detail_row("latency total", fmt::latency(row.latency_ms));
    let ttft = detail_row(
        "time to first token",
        row.first_byte_ms
            .map(fmt::ttft)
            .unwrap_or_else(|| "—".to_owned()),
    );
    let tps = detail_row(
        "generation speed",
        row.tps.map(fmt::tps).unwrap_or_else(|| "—".to_owned()),
    );
    let tokens = detail_row(
        "tokens in / out",
        format!(
            "{} / {}",
            row.input_tokens.unwrap_or(0),
            row.output_tokens.unwrap_or(0)
        ),
    );
    let reasoning = detail_row(
        "reasoning tokens",
        row.reasoning_tokens
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".to_owned()),
    );
    let cache_read = detail_row(
        "cache read tokens",
        row.cache_read_tokens
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".to_owned()),
    );
    let cache_write = detail_row(
        "cache write tokens",
        row.cache_write_tokens
            .map(|n| n.to_string())
            .unwrap_or_else(|| "—".to_owned()),
    );
    let cost = detail_row(
        "est. cost",
        row.cost_micro_usd
            .map(|micro| format!("~{}", fmt::cost(micro)))
            .unwrap_or_else(|| "—".to_owned()),
    );
    let billing_source = detail_row(
        "billing source",
        row.billing_source.clone().unwrap_or_else(|| "—".to_owned()),
    );
    view! {
        (latency)
        (ttft)
        (tps)
        (tokens)
        (reasoning)
        (cache_read)
        (cache_write)
        (cost)
        (billing_source)
    }
}

fn drawer_body(row: &RequestRow) -> View {
    let status = row.status;
    let error_body = row
        .response_body
        .as_deref()
        .is_some_and(fmt::response_has_error);
    let status_pill = view! { RequestStatusPill(status=status, error_body=error_body) };
    let date = fmt::date_ms(row.timestamp_ms);
    let id_row = drawer_id_row(&row.id);
    let model = row.model.clone().unwrap_or_else(|| "—".to_owned());
    let provider = row.provider.clone();
    let token_name = row.token_name.clone().unwrap_or_else(|| "—".to_owned());
    let protocol = protocol_label(row);
    let metrics = drawer_metrics(row);
    let trace_section = if row.request_body.is_some() || row.response_body.is_some() {
        view! {
            div(class="fe-stack") {
                div(class="fe-label-text") { "Trace" }
                div(class="fe-row") {
                    button(
                        class="fe-btn fe-btn--primary fe-btn--sm",
                        r#type="button",
                        "data-open-dialog"="trace-fullscreen-dialog"
                    ) { "Open full-screen trace" }
                }
            }
        }
    } else {
        View::new()
    };
    view! {
        div(class="fe-drawer__body") {
            div(class="fe-row") {
                (status_pill)
                span(class="fe-spacer") {}
                span(class="fe-mono fe-muted") { (date) }
            }
            dl(class="fe-kv") {
                (id_row)
                dt { "model" } dd(class="mono") { (model) }
                dt { "provider" } dd(class="mono") { (provider) }
                dt { "token" } dd { (token_name) }
                dt { "protocol" } dd(class="mono") { (protocol) }
                (metrics)
            }
            (trace_section)
        }
    }
}

fn trace_pane(
    title: &'static str,
    body: Option<&str>,
    empty_msg: &'static str,
    copy_label: &'static str,
) -> View {
    match body {
        Some(raw) => {
            let (formatted, kind) = fmt::trace_payload(raw);
            let copy_text = formatted.clone();
            view! {
                div(class="fe-trace-pane") {
                    div(class="fe-trace-pane__head") {
                        div(class="fe-row") {
                            span(class="fe-label-text") { (title) }
                            span(class="fe-badge") { (kind) }
                        }
                        button(
                            class="fe-copy",
                            r#type="button",
                            "data-copy"=copy_text,
                            "aria-label"=copy_label
                        ) { "Copy" }
                    }
                    pre(class="fe-trace-pre") { (formatted) }
                }
            }
        }
        None => view! {
            div(class="fe-trace-pane") {
                div(class="fe-trace-pane__head") {
                    span(class="fe-label-text") { (title) }
                }
                pre(class="fe-trace-pre fe-muted") { (empty_msg) }
            }
        },
    }
}

fn trace_fullscreen_modal(row: &RequestRow) -> View {
    if row.request_body.is_none() && row.response_body.is_none() {
        return View::new();
    }
    let error_body = row
        .response_body
        .as_deref()
        .is_some_and(fmt::response_has_error);
    let status_pill = view! { RequestStatusPill(status=row.status, error_body=error_body) };
    let model = row.model.clone().unwrap_or_else(|| "—".to_owned());
    let provider = row.provider.clone();
    let protocol = protocol_label(row);
    let latency = fmt::latency(row.latency_ms);
    let close_attrs = bare_marker("data-close-dialog");
    let req_pane = trace_pane(
        "Request",
        row.request_body.as_deref(),
        "No request body captured",
        "Copy request body",
    );
    let resp_pane = trace_pane(
        "Response",
        row.response_body.as_deref(),
        "No response body captured",
        "Copy response body",
    );
    view! {
        dialog(
            id="trace-fullscreen-dialog",
            class="fe-dialog fe-dialog--fullscreen",
            "aria-modal"="true",
            "aria-labelledby"="trace-fullscreen-title"
        ) {
            header(class="fe-dialog__head") {
                div(class="fe-row") {
                    h2(class="fe-dialog__title", id="trace-fullscreen-title") { "Trace" }
                    (status_pill)
                    span(class="fe-mono fe-muted") { (model) }
                    span(class="fe-mono fe-muted") { (provider) }
                    span(class="fe-mono fe-muted") { (protocol) }
                    span(class="fe-mono fe-muted") { (latency) }
                }
                button(
                    class="fe-close",
                    r#type="button",
                    "aria-label"="Close trace",
                    ..close_attrs
                ) { "×" }
            }
            div(class="fe-dialog__body") {
                div(class="fe-trace-split") {
                    (req_pane)
                    (resp_pane)
                }
            }
        }
    }
}

fn drawer_view(row: &RequestRow) -> View {
    let header = drawer_header();
    let body = drawer_body(row);
    let trace_modal = trace_fullscreen_modal(row);
    let open_attrs = bare_marker("open");
    view! {
        dialog(
            class="fe-drawer",
            "aria-modal"="true",
            "aria-label"="Request detail drawer",
            ..open_attrs
        ) {
            (header)
            (body)
            footer(class="fe-drawer__foot") {
                span(class="fe-help") { "Prompt and completion content is never stored." }
            }
        }
        (trace_modal)
    }
}

/// Renders the read-only detail drawer fragment (`L5 overlay`).
///
/// The footer sentence is a design-system invariant: prompt and completion
/// content is never stored.
pub(crate) fn drawer(row: &RequestRow) -> String {
    ssr::render(move || drawer_view(row))
}

fn protocol_label(row: &RequestRow) -> String {
    use ocp_pipeline_core::ProtocolFamily;
    match row.protocol {
        ProtocolFamily::AnthropicMessages => "anthropic/messages".to_owned(),
        ProtocolFamily::OpenAiResponses => "openai/responses".to_owned(),
        ProtocolFamily::OpenAiChatCompletions => "openai/chat-completions".to_owned(),
    }
}
