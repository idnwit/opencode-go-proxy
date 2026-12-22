//! Chat timeline components for reassembled trace blocks.

use sycamore::prelude::*;

use crate::components::bare_marker;
use crate::trace_messages::{BlockKind, ResponseFold, TraceBlock, TraceRole, TraceToolDef};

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

pub(crate) fn trace_chat_view(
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
