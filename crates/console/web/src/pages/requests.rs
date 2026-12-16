//! The request-history page (`L3 table-page` + drawer), copying `requests.html`.

use ocp_console_usecases::{HistoryPage, RequestFilters, RequestRow};
use ocp_kernel_metering::UsageStatus;

use crate::escape::esc;
use crate::fmt;
use crate::svg;

/// Status pill copying the sample: completed → ok `200`, incomplete → warn
/// `429`-style amber, failed → err `500`.
fn status_pill(status: UsageStatus) -> &'static str {
    match status {
        UsageStatus::Completed => r#"<span class="pill pill-ok">200</span>"#,
        UsageStatus::Incomplete => r#"<span class="pill pill-warn">incomplete</span>"#,
        UsageStatus::Failed => r#"<span class="pill pill-err">500</span>"#,
    }
}

/// Renders one history row copying the sample cell order.
pub(crate) fn row_html(row: &RequestRow) -> String {
    format!(
        r##"<tr hx-get="/requests/{}" hx-target="#request-drawer" hx-trigger="click"><td class="mono tnum">{}</td><td>{}</td><td class="mono">{}</td><td class="num">{}</td><td class="num">{}</td><td class="num">{}</td><td>{}</td></tr>"##,
        esc(&row.id),
        fmt::time_of_day(row.timestamp_ms),
        status_pill(row.status),
        esc(row.model.as_deref().unwrap_or("—")),
        fmt::latency(row.latency_ms),
        fmt::in_out(row.input_tokens, row.output_tokens),
        row.cost_micro_usd
            .map(fmt::cost)
            .unwrap_or_else(|| "—".to_owned()),
        esc(row.token_name.as_deref().unwrap_or("—")),
    )
}

fn option(value: &str, label: &str, selected: bool) -> String {
    let picked = if selected { " selected" } else { "" };
    format!(
        r#"<option value="{}"{}>{}</option>"#,
        esc(value),
        picked,
        esc(label)
    )
}

fn filter_bar(page: &HistoryPage, filters: &RequestFilters) -> String {
    let mut token_options = option("", "Token: all", filters.token.is_none());
    for (id, name) in &page.tokens {
        token_options.push_str(&option(
            id,
            name,
            filters.token.as_deref() == Some(id.as_str()),
        ));
    }
    let mut model_options = option("", "Model: all", filters.model.is_none());
    for model in &page.models {
        model_options.push_str(&option(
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
        model_options.push_str(&option(active, active, true));
    }
    let status_value = match filters.status {
        Some(UsageStatus::Completed) => "200",
        Some(UsageStatus::Incomplete) => "incomplete",
        Some(UsageStatus::Failed) => "500",
        None => "",
    };
    let status_options = [
        option("", "Status: all", status_value.is_empty()),
        option("200", "200", status_value == "200"),
        option("incomplete", "incomplete", status_value == "incomplete"),
        option("500", "500", status_value == "500"),
    ]
    .concat();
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
    format!(
        r#"    <form class="filter-bar" action="/requests" method="get" hx-get="/requests" hx-trigger="change" hx-target="main" hx-push-url="true">
      <select class="select-filter" name="token" aria-label="Filter by token">{token_options}</select>
      <select class="select-filter" name="model" aria-label="Filter by model">{model_options}</select>
      <select class="select-filter" name="status" aria-label="Filter by status">{status_options}</select>
      <input class="select-filter" type="date" name="from" value="{}" aria-label="Filter from date">
      <input class="select-filter" type="date" name="to" value="{}" aria-label="Filter to date">
      <span class="filter-spacer"></span><span class="filter-note">filters persist in URL</span>
    </form>"#,
        esc(&from_value),
        esc(&to_value),
    )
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
pub(crate) fn render(
    page: &HistoryPage,
    filters: &RequestFilters,
    bucket_counts: &[u64],
) -> String {
    let rows = if page.rows.is_empty() {
        r#"<tr><td colspan="7"><div class="empty-state"><p>No requests match these filters.</p></div></td></tr>"#.to_owned()
    } else {
        page.rows.iter().map(row_html).collect()
    };
    let footer = match &page.next_cursor {
        Some(cursor) => format!(
            r#"<div class="table-footer"><button class="btn btn-ghost" type="button" hx-get="/requests?cursor={}{}" hx-target="tbody" hx-swap="beforeend">Load more</button></div>"#,
            esc(cursor),
            filter_query(filters),
        ),
        None => String::new(),
    };
    let content = format!(
        r#"    <header class="title-row">
      <h1>Requests</h1>
    </header>
    {filters}
    <section class="panel" style="margin-bottom:20px"><div class="panel-body" style="padding:10px 14px">{histogram}</div></section>
    <section class="panel table-panel">
      <div class="table-scroll"><table class="data-table">
        <thead><tr><th>Time</th><th>Status</th><th>Model</th><th class="num">Latency</th><th class="num">In/out</th><th class="num">Cost</th><th>Token</th></tr></thead>
        <tbody>{rows}</tbody>
      </table></div>
      {footer}
    </section>"#,
        filters = filter_bar(page, filters),
        histogram = svg::histogram(bucket_counts),
    );
    crate::shell::main_column(&content)
}

/// Renders the read-only detail drawer fragment (`L5 overlay`).
///
/// The footer sentence is a design-system invariant: prompt and completion
/// content is never stored.
pub(crate) fn drawer(row: &RequestRow) -> String {
    let dt = |label: &str, value: String| {
        format!(
            r#"<div class="detail-row"><dt>{label}</dt><dd class="mono tnum">{value}</dd></div>"#
        )
    };
    format!(
        r#"<div class="drawer-backdrop" aria-hidden="true"></div>
<aside class="detail-drawer" id="request-drawer" aria-label="Request detail drawer">
  <header class="drawer-header"><h2 class="drawer-title">Request detail</h2><button class="icon-btn" type="button" data-close-drawer aria-label="Close request detail">×</button></header>
  <div class="drawer-body">
    <div class="drawer-status">{}<span class="mono tnum dim">{}</span></div>
    <dl class="detail-list">
      <div class="detail-row"><dt>request id</dt><dd class="with-copy"><span class="mono">{}</span><button class="copy-btn" type="button" data-copy="{}" aria-label="Copy request id">copy</button></dd></div>
      <div class="detail-row"><dt>model</dt><dd class="mono">{}</dd></div>
      <div class="detail-row"><dt>token</dt><dd>{}</dd></div>
      <div class="detail-row"><dt>protocol</dt><dd class="mono">{}</dd></div>
      {}
      {}
      {}
      {}
    </dl>
  </div>
  <footer class="drawer-footer">Prompt and completion content is never stored.</footer>
</aside>"#,
        status_pill(row.status),
        fmt::date_ms(row.timestamp_ms),
        esc(&row.id),
        esc(&row.id),
        esc(row.model.as_deref().unwrap_or("—")),
        esc(row.token_name.as_deref().unwrap_or("—")),
        protocol_label(row),
        dt("latency total", fmt::latency(row.latency_ms)),
        dt(
            "time to first token",
            row.first_byte_ms
                .map(fmt::latency)
                .unwrap_or_else(|| "—".to_owned()),
        ),
        dt(
            "tokens in / out",
            format!(
                "{} / {}",
                row.input_tokens.unwrap_or(0),
                row.output_tokens.unwrap_or(0)
            ),
        ),
        dt(
            "est. cost",
            row.cost_micro_usd
                .map(|micro| format!("~{}", fmt::cost(micro)))
                .unwrap_or_else(|| "—".to_owned()),
        ),
    )
}

fn protocol_label(row: &RequestRow) -> String {
    use ocp_pipeline_core::ProtocolFamily;
    match row.protocol {
        ProtocolFamily::AnthropicMessages => "anthropic/messages".to_owned(),
        ProtocolFamily::OpenAiResponses => "openai/responses".to_owned(),
        ProtocolFamily::OpenAiChatCompletions => "openai/chat-completions".to_owned(),
    }
}
