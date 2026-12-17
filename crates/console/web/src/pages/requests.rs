//! The request-history page (`L3 table-page` + drawer), copying `requests.html`.

use ocp_console_usecases::{HistoryPage, RequestFilters, RequestRow};
use ocp_kernel_metering::UsageStatus;
use sycamore::prelude::*;

use crate::components::{RequestRowView, RequestStatusPill, RequestTable, bare_marker};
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

fn filter_bar(page: &HistoryPage, filters: &RequestFilters) -> View {
    let token_options: Vec<View> =
        std::iter::once(option("", "Token: all", filters.token.is_none()))
            .chain(
                page.tokens.iter().map(|(id, name)| {
                    option(id, name, filters.token.as_deref() == Some(id.as_str()))
                }),
            )
            .collect();
    let mut model_options: Vec<View> = vec![option("", "Model: all", filters.model.is_none())];
    for model in &page.models {
        model_options.push(option(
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
        model_options.push(option(active, active, true));
    }
    let status_value = match filters.status {
        Some(UsageStatus::Completed) => "200",
        Some(UsageStatus::Incomplete) => "incomplete",
        Some(UsageStatus::Failed) => "500",
        None => "",
    };
    let status_options = vec![
        option("", "Status: all", status_value.is_empty()),
        option("200", "200", status_value == "200"),
        option("incomplete", "incomplete", status_value == "incomplete"),
        option("500", "500", status_value == "500"),
    ];
    // The `to` bound is stored exclusive one day past the picked date, so
    // the input renders the day before the stored midnight.
    let from_value = filters
        .from_ms
        .map(fmt::date_input_value)
        .unwrap_or_default();
    let to_value = filters
        .to_ms
        .map(|ms| fmt::date_input_value(ms.saturating_sub(86_400_000)))
        .unwrap_or_default();
    // One real form carries every filter control: a change anywhere submits
    // the full state, so filters combine instead of resetting each other.
    // htmx swaps `main` and pushes the URL; without JavaScript the same form
    // performs plain GET navigation to the identical URL.
    view! {
        form(
            class="filter-bar",
            action="/requests",
            method="get",
            "hx-get"="/requests",
            "hx-trigger"="change",
            "hx-target"="main",
            "hx-push-url"="true"
        ) {
            select(class="select-filter", name="token", "aria-label"="Filter by token") {
                (token_options)
            }
            select(class="select-filter", name="model", "aria-label"="Filter by model") {
                (model_options)
            }
            select(class="select-filter", name="status", "aria-label"="Filter by status") {
                (status_options)
            }
            input(
                class="select-filter",
                r#type="date",
                name="from",
                value=from_value,
                "aria-label"="Filter from date"
            )
            input(
                class="select-filter",
                r#type="date",
                name="to",
                value=to_value,
                "aria-label"="Filter to date"
            )
            span(class="filter-spacer") {}
            span(class="filter-note") { "filters persist in URL" }
        }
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
        let value = match status {
            UsageStatus::Completed => "200",
            UsageStatus::Incomplete => "incomplete",
            UsageStatus::Failed => "500",
        };
        parts.push(format!("status={value}"));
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

/// Renders the full `<main>` fragment for the requests page.
pub(crate) fn render(page: &HistoryPage, filters: &RequestFilters, bucket_counts: &[u64]) -> View {
    let filters_view = filter_bar(page, filters);
    let histogram = svg::histogram(bucket_counts);
    let footer = match &page.next_cursor {
        Some(cursor) => {
            let url = format!("/requests?cursor={}{}", cursor, filter_query(filters));
            let footer = view! {
                div(class="table-footer") {
                    button(
                        class="btn btn-ghost",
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
    let content = view! {
        header(class="title-row") {
            h1 { "Requests" }
        }
        (filters_view)
        section(class="panel", style="margin-bottom:20px") {
            div(class="panel-body", style="padding:10px 14px") { (histogram) }
        }
        section(class="panel table-panel") {
            RequestTable(
                rows=page.rows.clone(),
                cost_heading="Cost",
                empty_message="No requests match these filters."
            )
            (footer)
        }
    };
    crate::shell::main_column(content)
}

fn detail_row(label: &'static str, value: String) -> View {
    view! {
        div(class="detail-row") {
            dt { (label) }
            dd(class="mono tnum") { (value) }
        }
    }
}

fn drawer_view(row: &RequestRow) -> View {
    let status = row.status;
    let status_pill = view! { RequestStatusPill(status=status) };
    let date = fmt::date_ms(row.timestamp_ms);
    let id_text = row.id.clone();
    let id_attr = row.id.clone();
    let model = row.model.clone().unwrap_or_else(|| "—".to_owned());
    let token_name = row.token_name.clone().unwrap_or_else(|| "—".to_owned());
    let protocol = protocol_label(row);
    let latency = detail_row("latency total", fmt::latency(row.latency_ms));
    let ttft = detail_row(
        "time to first token",
        row.first_byte_ms
            .map(fmt::latency)
            .unwrap_or_else(|| "—".to_owned()),
    );
    let tokens = detail_row(
        "tokens in / out",
        format!(
            "{} / {}",
            row.input_tokens.unwrap_or(0),
            row.output_tokens.unwrap_or(0)
        ),
    );
    let cost = detail_row(
        "est. cost",
        row.cost_micro_usd
            .map(|micro| format!("~{}", fmt::cost(micro)))
            .unwrap_or_else(|| "—".to_owned()),
    );
    let close_attrs = bare_marker("data-close-drawer");
    view! {
        div(class="drawer-backdrop", "aria-hidden"="true") {}
        aside(
            class="detail-drawer",
            id="request-drawer",
            "aria-label"="Request detail drawer"
        ) {
            header(class="drawer-header") {
                h2(class="drawer-title") { "Request detail" }
                button(
                    class="icon-btn",
                    r#type="button",
                    "aria-label"="Close request detail",
                    ..close_attrs
                ) { "×" }
            }
            div(class="drawer-body") {
                div(class="drawer-status") {
                    (status_pill)
                    span(class="mono tnum dim") { (date) }
                }
                dl(class="detail-list") {
                    div(class="detail-row") {
                        dt { "request id" }
                        dd(class="with-copy") {
                            span(class="mono") { (id_text) }
                            button(
                                class="copy-btn",
                                r#type="button",
                                "data-copy"=id_attr,
                                "aria-label"="Copy request id"
                            ) { "copy" }
                        }
                    }
                    div(class="detail-row") { dt { "model" } dd(class="mono") { (model) } }
                    div(class="detail-row") { dt { "token" } dd { (token_name) } }
                    div(class="detail-row") { dt { "protocol" } dd(class="mono") { (protocol) } }
                    (latency)
                    (ttft)
                    (tokens)
                    (cost)
                }
            }
            footer(class="drawer-footer") { "Prompt and completion content is never stored." }
        }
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
