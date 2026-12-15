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

fn filter_bar(page: &HistoryPage, filters: &RequestFilters) -> String {
    let mut token_options = String::from("<option>Token: all</option>");
    for (_id, name) in &page.tokens {
        token_options.push_str(&format!("<option>{}</option>", esc(name)));
    }
    let mut model_options = String::from("<option>Model: all</option>");
    for model in &page.models {
        model_options.push_str(&format!("<option>{}</option>", esc(model)));
    }
    let _ = filters;
    format!(
        r#"    <div class="filter-bar">
      <select class="select-filter" hx-get="/requests" hx-trigger="change" hx-target="main" aria-label="Filter by token">{token_options}</select>
      <select class="select-filter" hx-get="/requests" hx-trigger="change" hx-target="main" aria-label="Filter by model">{model_options}</select>
      <select class="select-filter" hx-get="/requests" hx-trigger="change" hx-target="main" aria-label="Filter by status"><option>Status: all</option><option>200</option><option>incomplete</option><option>500</option></select>
      <span class="filter-spacer"></span><span class="filter-note">filters persist in URL</span>
    </div>"#
    )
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
            r#"<div class="table-footer"><button class="btn btn-ghost" type="button" hx-get="/requests?cursor={}" hx-target="tbody" hx-swap="beforeend">Load more</button></div>"#,
            esc(cursor)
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
