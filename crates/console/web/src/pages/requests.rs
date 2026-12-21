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
use crate::trace_messages::{BlockKind, ResponseFold, TraceBlock, TraceRole, TraceToolDef};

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

fn role_gutter(role: TraceRole) -> (&'static str, &'static str) {
    match role {
        TraceRole::System => ("fe-chat-role fe-chat-role--system", "system"),
        TraceRole::User => ("fe-chat-role fe-chat-role--user", "user"),
        TraceRole::Assistant => ("fe-chat-role fe-chat-role--assistant", "assistant"),
        TraceRole::Tool => ("fe-chat-role fe-chat-role--tool", "tool"),
    }
}

fn chat_row(role: TraceRole, content: View) -> View {
    let (gutter_class, label) = role_gutter(role);
    let label = label.to_owned();
    view! {
        div(class="fe-chat-row") {
            div(class=gutter_class) { (label) }
            (content)
        }
    }
}

fn id_span(id: &Option<String>) -> View {
    match id {
        Some(id) => {
            let id = id.clone();
            view! { span(class="fe-chat-tool__id") { (id) } }
        }
        None => View::new(),
    }
}

fn chat_block_view(block: &TraceBlock, tool_name: Option<&str>) -> Option<View> {
    let content: View = match block.kind {
        BlockKind::Text if block.role == TraceRole::System => {
            let summary = format!("System prompt — {} chars", block.text.chars().count());
            let text = block.text.clone();
            let open_attrs = if block.text.chars().count() <= 200 {
                bare_marker("open")
            } else {
                Attributes::new()
            };
            view! {
                details(class="fe-chat-details", ..open_attrs) {
                    summary { (summary) }
                    pre { (text) }
                }
            }
        }
        BlockKind::Text => {
            let text = block.text.clone();
            view! { div(class="fe-chat-bubble") { (text) } }
        }
        BlockKind::Thinking if block.text.is_empty() => return None,
        BlockKind::Thinking => {
            let summary = format!("Thinking — {} chars", block.text.chars().count());
            let text = block.text.clone();
            view! {
                details(class="fe-chat-details") {
                    summary { (summary) }
                    pre { (text) }
                }
            }
        }
        BlockKind::ToolCall => {
            let name = block.name.clone().unwrap_or_else(|| "tool".to_owned());
            let id_view = id_span(&block.id);
            let arguments = block.arguments.clone().unwrap_or_else(|| "{}".to_owned());
            let summary = format!("input — {} chars", arguments.chars().count());
            view! {
                div(class="fe-chat-tool") {
                    div(class="fe-chat-tool__head") {
                        span(class="fe-chat-tool__name") { (name) }
                        (id_view)
                    }
                    details(class="fe-chat-details") {
                        summary { (summary) }
                        pre { (arguments) }
                    }
                }
            }
        }
        BlockKind::ToolResult => {
            let name = tool_name.unwrap_or("tool result").to_owned();
            let id_view = id_span(&block.id);
            let text = block.text.clone();
            let summary = format!("output — {} chars", text.chars().count());
            view! {
                div(class="fe-chat-tool") {
                    div(class="fe-chat-tool__head") {
                        span(class="fe-chat-tool__name") { (name) }
                        (id_view)
                    }
                    details(class="fe-chat-details") {
                        summary { (summary) }
                        pre { (text) }
                    }
                }
            }
        }
        BlockKind::Placeholder => {
            let text = block.text.clone();
            view! { div(class="fe-chat-bubble fe-chat-bubble--muted") { (text) } }
        }
    };
    Some(chat_row(block.role, content))
}

/// Renders a block sequence, resolving each tool result's paired call name
/// by matching block ids against earlier tool calls in the same sequence.
fn chat_blocks_view(blocks: &[TraceBlock]) -> Vec<View> {
    let mut call_names: Vec<(&str, &str)> = Vec::new();
    for block in blocks {
        if block.kind == BlockKind::ToolCall
            && let (Some(id), Some(name)) = (block.id.as_deref(), block.name.as_deref())
        {
            call_names.push((id, name));
        }
    }
    blocks
        .iter()
        .filter_map(|block| {
            let resolved = (block.kind == BlockKind::ToolResult)
                .then_some(block.id.as_deref())
                .flatten()
                .and_then(|id| call_names.iter().find(|(call_id, _)| *call_id == id))
                .map(|(_, name)| *name);
            chat_block_view(block, resolved)
        })
        .collect()
}

fn trace_chat_chip(
    req_blocks: &Option<Vec<TraceBlock>>,
    resp_fold: &Option<ResponseFold>,
    req_raw: Option<&str>,
    resp_raw: Option<&str>,
) -> View {
    let mut chip_parts: Vec<String> = Vec::new();
    if let Some(blocks) = req_blocks {
        chip_parts.push(format!("{} request blocks", blocks.len()));
    } else if req_raw.is_some() {
        chip_parts.push("request not reassembled".to_owned());
    }
    if let Some(fold) = resp_fold {
        if fold.event_count > 0 {
            chip_parts.push(format!("folded from {} SSE events", fold.event_count));
        } else {
            chip_parts.push("non-streaming response".to_owned());
        }
    } else if resp_raw.is_some() {
        chip_parts.push("response not reassembled".to_owned());
    }
    let chip = chip_parts.join(" · ");
    if chip.is_empty() {
        View::new()
    } else {
        view! { span { (chip) } }
    }
}

fn trace_request_timeline(req_blocks: Option<Vec<TraceBlock>>, req_raw: Option<&str>) -> Vec<View> {
    match req_blocks {
        Some(blocks) => chat_blocks_view(&blocks),
        None if req_raw.is_some() => vec![chat_row(
            TraceRole::User,
            view! { div(class="fe-chat-bubble fe-chat-bubble--muted") {
                "Request body could not be reassembled as a conversation — switch to Raw to inspect it."
            } },
        )],
        None => Vec::new(),
    }
}

fn trace_response_timeline(resp_fold: &Option<ResponseFold>, resp_raw: Option<&str>) -> Vec<View> {
    match resp_fold {
        Some(fold) => {
            let divider_text = if fold.event_count > 0 {
                format!("Response — folded from {} SSE events", fold.event_count)
            } else {
                "Response".to_owned()
            };
            let mut timeline = vec![view! { div(class="fe-chat-divider") { (divider_text) } }];
            if let Some(error) = &fold.error {
                let text = format!("Error: {error}");
                timeline.push(chat_row(
                    TraceRole::Assistant,
                    view! { div(class="fe-chat-bubble fe-chat-bubble--muted") { (text) } },
                ));
            } else {
                timeline.extend(chat_blocks_view(&fold.blocks));
            }
            timeline
        }
        None if resp_raw.is_some() => vec![chat_row(
            TraceRole::Assistant,
            view! { div(class="fe-chat-bubble fe-chat-bubble--muted") {
                "Response body could not be reassembled as a conversation — switch to Raw to inspect it."
            } },
        )],
        None => Vec::new(),
    }
}

fn trace_chat_foot(resp_fold: &Option<ResponseFold>) -> View {
    let Some(fold) = resp_fold else {
        return View::new();
    };
    let mut parts: Vec<String> = Vec::new();
    if let Some(stop_reason) = &fold.usage.stop_reason {
        parts.push(stop_reason.clone());
    }
    if let Some(n) = fold.usage.input_tokens {
        parts.push(format!("in {n}"));
    }
    if let Some(n) = fold.usage.output_tokens {
        parts.push(format!("out {n}"));
    }
    if let Some(n) = fold.usage.cache_read_tokens {
        parts.push(format!("cache read {n}"));
    }
    if let Some(n) = fold.usage.cache_write_tokens {
        parts.push(format!("cache write {n}"));
    }
    if parts.is_empty() {
        return View::new();
    }
    let spans: Vec<View> = parts
        .into_iter()
        .map(|part| view! { span { (part) } })
        .collect();
    view! { div(class="fe-chat-foot") { (spans) } }
}

fn trace_tools_view(tools: &[TraceToolDef]) -> Vec<View> {
    if tools.is_empty() {
        return Vec::new();
    }
    let divider = format!("Available tools ({})", tools.len());
    let mut views = vec![
        view! { div(class="fe-chat-divider") { (divider) } },
        view! { div(class="fe-muted") { "Declared in request — not calls" } },
    ];
    for tool in tools {
        let description_view: View = match &tool.description {
            Some(description) => {
                let description = description.clone();
                view! { span(class="fe-muted") { (description) } }
            }
            None => View::new(),
        };
        let schema_view: View = match &tool.schema {
            Some(schema) => {
                let schema = schema.clone();
                view! {
                    details(class="fe-chat-details") {
                        summary { "parameters schema" }
                        pre { (schema) }
                    }
                }
            }
            None => View::new(),
        };
        let name = tool.name.clone();
        views.push(view! {
            div(class="fe-chat-row") {
                div(class="fe-chat-role") { "tools" }
                div(class="fe-chat-tool fe-chat-tool--def") {
                    div(class="fe-chat-tool__head") {
                        span(class="fe-chat-tool__name") { (name) }
                        (description_view)
                    }
                    (schema_view)
                }
            }
        });
    }
    views
}

fn trace_chat_view(
    req_blocks: Option<Vec<TraceBlock>>,
    resp_fold: Option<ResponseFold>,
    req_raw: Option<&str>,
    resp_raw: Option<&str>,
    tools: Vec<TraceToolDef>,
) -> View {
    let chip_view = trace_chat_chip(&req_blocks, &resp_fold, req_raw, resp_raw);
    let mut timeline = trace_tools_view(&tools);
    timeline.extend(trace_request_timeline(req_blocks, req_raw));
    timeline.extend(trace_response_timeline(&resp_fold, resp_raw));
    let foot = trace_chat_foot(&resp_fold);
    view! {
        div(class="fe-trace-chat") {
            div(class="fe-trace-chat__head") {
                span { "Conversation" }
                (chip_view)
            }
            div(class="fe-trace-chat__timeline") {
                (timeline)
            }
            (foot)
        }
    }
}

fn trace_mode_toggle(reassemblable: bool, default_mode: &str) -> View {
    if !reassemblable {
        return View::new();
    }
    let messages_pressed = if default_mode == "messages" {
        "true"
    } else {
        "false"
    };
    let raw_pressed = if default_mode == "raw" {
        "true"
    } else {
        "false"
    };
    view! {
        div(class="fe-seg") {
            button(
                class="fe-seg__btn",
                r#type="button",
                "data-trace-mode-btn"="messages",
                "aria-pressed"=messages_pressed,
                "aria-label"="Messages preview"
            ) { "Messages" }
            button(
                class="fe-seg__btn",
                r#type="button",
                "data-trace-mode-btn"="raw",
                "aria-pressed"=raw_pressed,
                "aria-label"="Raw preview"
            ) { "Raw" }
        }
    }
}

fn trace_fold_pair(row: &RequestRow) -> (Option<Vec<TraceBlock>>, Option<ResponseFold>) {
    let req_blocks = row
        .request_body
        .as_deref()
        .and_then(|raw| crate::trace_messages::request_blocks(row.protocol, raw));
    let resp_fold = row
        .response_body
        .as_deref()
        .and_then(|raw| crate::trace_messages::response_fold(row.protocol, raw));
    (req_blocks, resp_fold)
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
    let (req_blocks, resp_fold) = trace_fold_pair(row);
    let tools = row
        .request_body
        .as_deref()
        .map(|raw| crate::trace_messages::request_tools(row.protocol, raw))
        .unwrap_or_default();
    let reassemblable = req_blocks.is_some() || resp_fold.is_some();
    let default_mode = if reassemblable { "messages" } else { "raw" };
    let toggle = trace_mode_toggle(reassemblable, default_mode);
    let chat_view: View = if reassemblable {
        trace_chat_view(
            req_blocks,
            resp_fold,
            row.request_body.as_deref(),
            row.response_body.as_deref(),
            tools,
        )
    } else {
        View::new()
    };
    view! {
        dialog(
            id="trace-fullscreen-dialog",
            class="fe-dialog fe-dialog--fullscreen",
            "aria-modal"="true",
            "aria-labelledby"="trace-fullscreen-title",
            "data-trace-mode"=default_mode
        ) {
            header(class="fe-dialog__head") {
                div(class="fe-row") {
                    h2(class="fe-dialog__title", id="trace-fullscreen-title") { "Trace" }
                    (status_pill)
                    span(class="fe-mono fe-muted") { (model) }
                    span(class="fe-mono fe-muted") { (provider) }
                    span(class="fe-mono fe-muted") { (protocol) }
                    span(class="fe-mono fe-muted") { (latency) }
                    (toggle)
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
                (chat_view)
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
