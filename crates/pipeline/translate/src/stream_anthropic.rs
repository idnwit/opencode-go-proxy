//! Anthropic Messages event emission for the chat-stream translator.

use serde_json::{Value, json};

use crate::response::{anthropic_stop_reason, anthropic_usage};
use crate::stream::ChatStreamTranslator;

#[derive(Default)]
pub(crate) struct AnthropicStreamState {
    next_index: usize,
    active: Option<ActiveBlock>,
}

#[derive(Clone, Copy)]
enum ActiveBlock {
    Text { index: usize },
    Thinking { index: usize },
}

pub(crate) fn start(translator: &ChatStreamTranslator) -> Vec<u8> {
    event(
        "message_start",
        json!({
            "type":"message_start",
            "message":{
                "id":translator.id,
                "type":"message",
                "role":"assistant",
                "model":translator.model,
                "content":[],
                "usage":{"input_tokens":0,"output_tokens":0},
            }
        }),
    )
}

pub(crate) fn reasoning_delta(
    translator: &mut ChatStreamTranslator,
    reasoning: &str,
) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if !matches!(
        translator.anthropic.active,
        Some(ActiveBlock::Thinking { .. })
    ) {
        out.extend(close_active(translator));
        let index = translator.anthropic.next_index;
        translator.anthropic.next_index += 1;
        translator.anthropic.active = Some(ActiveBlock::Thinking { index });
        out.push(event(
            "content_block_start",
            json!({
                "type":"content_block_start",
                "index":index,
                "content_block":{"type":"thinking","thinking":"","signature":""},
            }),
        ));
    }
    let Some(ActiveBlock::Thinking { index }) = translator.anthropic.active else {
        return out;
    };
    out.push(event(
        "content_block_delta",
        json!({
            "type":"content_block_delta",
            "index":index,
            "delta":{"type":"thinking_delta","thinking":reasoning},
        }),
    ));
    out
}

pub(crate) fn text_delta(translator: &mut ChatStreamTranslator, text: &str) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    if !matches!(translator.anthropic.active, Some(ActiveBlock::Text { .. })) {
        out.extend(close_active(translator));
        let index = translator.anthropic.next_index;
        translator.anthropic.next_index += 1;
        translator.anthropic.active = Some(ActiveBlock::Text { index });
        out.push(event(
            "content_block_start",
            json!({
                "type":"content_block_start",
                "index":index,
                "content_block":{"type":"text","text":""},
            }),
        ));
    }
    let Some(ActiveBlock::Text { index }) = translator.anthropic.active else {
        return out;
    };
    out.push(event(
        "content_block_delta",
        json!({
            "type":"content_block_delta",
            "index":index,
            "delta":{"type":"text_delta","text":text},
        }),
    ));
    out
}

pub(crate) fn terminal(translator: &mut ChatStreamTranslator) -> Vec<Vec<u8>> {
    let mut out = close_active(translator);
    out.extend(terminal_tool_events(translator));
    out.push(event(
        "message_delta",
        json!({
            "type":"message_delta",
            "delta":{
                "stop_reason":anthropic_stop_reason(translator.finish_reason.as_deref()),
                "stop_sequence":null,
            },
            "usage":anthropic_usage(translator.usage.as_ref()),
        }),
    ));
    out.push(event("message_stop", json!({"type":"message_stop"})));
    out
}

fn terminal_tool_events(translator: &mut ChatStreamTranslator) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let tools = std::mem::take(&mut translator.tools);
    for (tool_index, tool) in tools {
        let Some(name) = tool.name.clone() else {
            continue;
        };
        let index = translator.anthropic.next_index;
        translator.anthropic.next_index += 1;
        let id = tool
            .id
            .clone()
            .unwrap_or_else(|| format!("call_{tool_index}"));
        out.push(event(
            "content_block_start",
            json!({
                "type":"content_block_start",
                "index":index,
                "content_block":{"type":"tool_use","id":id,"name":name,"input":{}},
            }),
        ));
        if !tool.arguments.is_empty() {
            out.push(event(
                "content_block_delta",
                json!({
                    "type":"content_block_delta",
                    "index":index,
                    "delta":{"type":"input_json_delta","partial_json":tool.arguments},
                }),
            ));
        }
        out.push(event(
            "content_block_stop",
            json!({"type":"content_block_stop","index":index}),
        ));
    }
    out
}

fn close_active(translator: &mut ChatStreamTranslator) -> Vec<Vec<u8>> {
    let Some(active) = translator.anthropic.active.take() else {
        return Vec::new();
    };
    let index = match active {
        ActiveBlock::Text { index } | ActiveBlock::Thinking { index } => index,
    };
    let mut out = Vec::new();
    if matches!(active, ActiveBlock::Thinking { .. }) {
        out.push(event(
            "content_block_delta",
            json!({
                "type":"content_block_delta",
                "index":index,
                "delta":{"type":"signature_delta","signature":""},
            }),
        ));
    }
    out.push(event(
        "content_block_stop",
        json!({"type":"content_block_stop","index":index}),
    ));
    out
}

fn event(kind: &str, data: Value) -> Vec<u8> {
    let data = serde_json::to_string(&data).unwrap_or_else(|_| "{}".to_owned());
    format!("event: {kind}\ndata: {data}\n\n").into_bytes()
}
