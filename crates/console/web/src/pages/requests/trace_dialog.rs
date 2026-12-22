//! Full-screen trace dialog: folds captured bodies and wires both previews.

use ocp_console_usecases::RequestRow;
use sycamore::prelude::*;

use super::drawer::protocol_label;
use crate::components::{RequestStatusPill, bare_marker, trace_chat_view};
use crate::fmt;
use crate::trace_messages::{ResponseFold, TraceBlock};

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

pub(super) fn trace_fullscreen_modal(row: &RequestRow) -> View {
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
