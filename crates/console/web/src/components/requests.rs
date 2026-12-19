//! Request history table and row components shared by three pages.

use ocp_console_usecases::RequestRow;
use ocp_kernel_metering::UsageStatus;
use sycamore::prelude::*;

use crate::fmt;

use super::primitives::{EmptyState, PillTone, StatusPill};

/// Status pill for a usage record status (`status pill` catalog component).
#[component(inline_props)]
pub(crate) fn RequestStatusPill(
    status: UsageStatus,
    #[prop(default = false)] error_body: bool,
) -> View {
    let (tone, label) = match status {
        UsageStatus::Completed if error_body => (PillTone::Err, "error"),
        UsageStatus::Completed => (PillTone::Ok, "200"),
        UsageStatus::Incomplete => (PillTone::Warn, "incomplete"),
        UsageStatus::Failed => (PillTone::Err, "500"),
    };
    view! {
        StatusPill(tone=tone, label=label)
    }
}

/// Props for [`RequestRowView`].
#[derive(Props)]
pub(crate) struct RequestRowViewProps {
    row: RequestRow,
}

/// One clickable request-history row (`data table` catalog component).
#[component]
pub(crate) fn RequestRowView(props: RequestRowViewProps) -> View {
    let row = props.row;
    let hx_get = format!("/requests/{}", row.id);
    let time = fmt::time_of_day(row.timestamp_ms);
    let status = row.status;
    let error_body = row
        .response_body
        .as_deref()
        .is_some_and(fmt::response_has_error);
    let status_pill = view! { RequestStatusPill(status=status, error_body=error_body) };
    let model = row.model.unwrap_or_else(|| "—".to_owned());
    let latency = fmt::latency(row.latency_ms);
    let ttft = row
        .first_byte_ms
        .map(fmt::ttft)
        .unwrap_or_else(|| "—".to_owned());
    let tps = row.tps.map(fmt::tps).unwrap_or_else(|| "—".to_owned());
    let in_out = fmt::in_out(row.input_tokens, row.output_tokens);
    let cost = row
        .cost_micro_usd
        .map(fmt::cost)
        .unwrap_or_else(|| "—".to_owned());
    let token_name = row.token_name.unwrap_or_else(|| "—".to_owned());
    let row_attrs = super::bare_marker("data-row-open");
    view! {
        tr(
            tabindex="0",
            "aria-label"="Open request detail",
            "hx-get"=hx_get,
            "hx-target"="#request-drawer",
            "hx-trigger"="click, keyup[key=='Enter'] from:this",
            "hx-swap"="innerHTML",
            ..row_attrs
        ) {
            td(class="fe-mono") { (time) }
            td { (status_pill) }
            td(class="fe-mono") { (model) }
            td(class="num") { (latency) }
            td(class="num") { (ttft) }
            td(class="num") { (tps) }
            td(class="num") { (in_out) }
            td(class="num") { (cost) }
            td { (token_name) }
        }
    }
}

/// Props for [`RequestTable`].
#[derive(Props)]
pub(crate) struct RequestTableProps {
    rows: Vec<RequestRow>,
    #[prop(setter(into))]
    empty_message: String,
    cost_heading: &'static str,
}

/// Request table shell (`data table` catalog component).
#[component]
pub(crate) fn RequestTable(props: RequestTableProps) -> View {
    let empty_message = props.empty_message;
    let cost_heading = props.cost_heading;
    let body: View = if props.rows.is_empty() {
        let empty = view! { EmptyState(message=empty_message) };
        view! {
            tr {
                td(class="fe-table__empty", colspan="9") { (empty) }
            }
        }
    } else {
        let rendered: Vec<View> = props
            .rows
            .into_iter()
            .map(|row| view! { RequestRowView(row=row) })
            .collect();
        View::from(rendered)
    };
    view! {
        div(class="fe-table-wrap") {
            table(class="fe-table") {
                thead {
                    tr {
                        th { "Time" }
                        th { "Status" }
                        th { "Model" }
                        th(class="num") { "Latency" }
                        th(class="num") { "TTFT" }
                        th(class="num") { "TPS" }
                        th(class="num") { "In/out" }
                        th(class="num") { (cost_heading) }
                        th { "Token" }
                    }
                }
                tbody { (body) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    fn sample_row(status: UsageStatus) -> RequestRow {
        RequestRow {
            id: "req-1".to_owned(),
            timestamp_ms: 1_708_560_000_000,
            status,
            provider: "opencode-go".to_owned(),
            model: Some("kimi-k3".to_owned()),
            protocol: ocp_pipeline_core::ProtocolFamily::OpenAiResponses,
            input_tokens: Some(1_000),
            output_tokens: Some(200),
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_micro_usd: Some(12_100),
            billing_source: Some("subscription".to_owned()),
            latency_ms: 1_840,
            first_byte_ms: Some(120),
            tps: Some(116.3),
            downstream_key_id: "key-1".to_owned(),
            token_name: Some("laptop".to_owned()),
            session_id: "sess-1".to_owned(),
            upstream_key_id: "uk-1".to_owned(),
            request_body: None,
            response_body: None,
        }
    }

    #[test]
    fn request_table_renders_empty_teaching_row() {
        let html = ssr::render(|| {
            view! {
                RequestTable(
                    rows=Vec::new(),
                    cost_heading="Cost",
                    empty_message="No requests match these filters."
                )
            }
        });
        assert!(
            html.contains(r#"<td class="fe-table__empty" colspan="9">"#),
            "case=colspan: {html}"
        );
        assert!(
            html.contains(
                r#"<div class="fe-empty"><p class="fe-empty__body">No requests match these filters.</p></div>"#
            ),
            "case=empty text: {html}"
        );
        assert!(
            html.contains(r#"<th class="num">Cost</th>"#),
            "case=cost heading: {html}"
        );
    }

    #[test]
    fn request_row_renders_click_attributes_and_status() {
        let row = sample_row(UsageStatus::Failed);
        let html = ssr::render(move || view! { RequestRowView(row=row) });
        assert!(
            html.starts_with(r#"<tr tabindex="0""#),
            "case=row keyboard attrs: {html}"
        );
        assert!(
            html.contains(" data-row-open"),
            "case=row open attr: {html}"
        );
        assert!(
            html.contains(
                r##"hx-get="/requests/req-1" hx-target="#request-drawer" hx-trigger="click, keyup[key=='Enter'] from:this" hx-swap="innerHTML""##
            ),
            "case=row htmx attrs: {html}"
        );
        assert!(
            html.contains(r#"<span class="fe-badge fe-badge--err">500</span>"#),
            "case=failed pill: {html}"
        );
        assert!(
            html.contains(r#"<td class="fe-mono">kimi-k3</td>"#),
            "case=model: {html}"
        );
        assert!(
            html.contains(r#"<td class="num">$0.0121</td>"#),
            "case=cost: {html}"
        );
        assert!(
            html.contains(r#"<td>laptop</td>"#),
            "case=token name: {html}"
        );
    }
}
