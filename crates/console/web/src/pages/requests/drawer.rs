//! Read-only request detail drawer.

use ocp_console_usecases::RequestRow;
use sycamore::prelude::*;

use super::trace_dialog::trace_fullscreen_modal;
use crate::components::{RequestStatusPill, bare_marker};
use crate::{fmt, ssr};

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

pub(super) fn protocol_label(row: &RequestRow) -> String {
    use ocp_pipeline_core::ProtocolFamily;
    match row.protocol {
        ProtocolFamily::AnthropicMessages => "anthropic/messages".to_owned(),
        ProtocolFamily::OpenAiResponses => "openai/responses".to_owned(),
        ProtocolFamily::OpenAiChatCompletions => "openai/chat-completions".to_owned(),
    }
}
