//! Anthropic Messages SSE folding.

use serde_json::Value;

use super::json::{pretty_json_str, str_field, u64_field};
use super::sse::{SseEvent, error_from_event, event_name};
use super::{
    BlockKind, ResponseFold, ResponseUsage, TraceRole, text_block, thinking_block, tool_call_block,
};

struct AnthBlock {
    kind: BlockKind,
    text: String,
    name: Option<String>,
    id: Option<String>,
    args: String,
}

impl AnthBlock {
    fn new(kind: BlockKind, name: Option<String>, id: Option<String>) -> Self {
        Self {
            kind,
            text: String::new(),
            name,
            id,
            args: String::new(),
        }
    }
}

fn anthropic_event_index(event: &SseEvent) -> usize {
    event.data.get("index").and_then(Value::as_u64).unwrap_or(0) as usize
}

fn anthropic_start_block(
    blocks_by_index: &mut std::collections::BTreeMap<usize, AnthBlock>,
    event: &SseEvent,
) {
    let index = anthropic_event_index(event);
    let block = event.data.get("content_block");
    let (kind, name, id) = match block.and_then(|b| str_field(b, "type")) {
        Some("text") => (BlockKind::Text, None, None),
        Some("thinking") => (BlockKind::Thinking, None, None),
        Some("tool_use") => (
            BlockKind::ToolCall,
            block.and_then(|b| str_field(b, "name")).map(str::to_owned),
            block.and_then(|b| str_field(b, "id")).map(str::to_owned),
        ),
        _ => (BlockKind::Text, None, None),
    };
    blocks_by_index
        .entry(index)
        .or_insert(AnthBlock::new(kind, name, id));
}

fn anthropic_delta_kind(delta: Option<&Value>) -> BlockKind {
    match delta.and_then(|d| str_field(d, "type")) {
        Some("thinking_delta") => BlockKind::Thinking,
        Some("input_json_delta") => BlockKind::ToolCall,
        _ => BlockKind::Text,
    }
}

fn anthropic_apply_delta(
    blocks_by_index: &mut std::collections::BTreeMap<usize, AnthBlock>,
    event: &SseEvent,
) {
    let index = anthropic_event_index(event);
    let delta = event.data.get("delta");
    let entry = blocks_by_index
        .entry(index)
        .or_insert_with(|| AnthBlock::new(anthropic_delta_kind(delta), None, None));
    match delta.and_then(|d| str_field(d, "type")) {
        Some("text_delta") => {
            if let Some(text) = delta.and_then(|d| str_field(d, "text")) {
                entry.text.push_str(text);
            }
        }
        Some("thinking_delta") => {
            if let Some(text) = delta.and_then(|d| str_field(d, "thinking")) {
                entry.text.push_str(text);
            }
        }
        Some("input_json_delta") => {
            if let Some(partial) = delta.and_then(|d| str_field(d, "partial_json")) {
                entry.args.push_str(partial);
            }
        }
        _ => {}
    }
}

fn anthropic_apply_message_delta(usage: &mut ResponseUsage, event: &SseEvent) {
    if let Some(delta) = event.data.get("delta")
        && let Some(reason) = str_field(delta, "stop_reason")
    {
        usage.stop_reason = Some(reason.to_owned());
    }
    let Some(u) = event.data.get("usage") else {
        return;
    };
    if let Some(v) = u64_field(u, "input_tokens") {
        usage.input_tokens = Some(v);
    }
    if let Some(v) = u64_field(u, "output_tokens") {
        usage.output_tokens = Some(v);
    }
    if let Some(v) = u64_field(u, "cache_read_input_tokens") {
        usage.cache_read_tokens = Some(v);
    }
    if let Some(v) = u64_field(u, "cache_creation_input_tokens") {
        usage.cache_write_tokens = Some(v);
    }
}

fn anthropic_finish(
    blocks_by_index: std::collections::BTreeMap<usize, AnthBlock>,
    usage: ResponseUsage,
    error: Option<String>,
    event_count: usize,
) -> ResponseFold {
    if let Some(error) = error {
        return ResponseFold {
            error: Some(error),
            event_count,
            ..Default::default()
        };
    }
    let blocks = blocks_by_index
        .into_values()
        .map(|block| match block.kind {
            BlockKind::ToolCall => tool_call_block(
                TraceRole::Assistant,
                block.name,
                block.id,
                (!block.args.is_empty()).then(|| pretty_json_str(&block.args)),
            ),
            BlockKind::Thinking => thinking_block(TraceRole::Assistant, block.text),
            _ => text_block(TraceRole::Assistant, block.text),
        })
        .collect();
    ResponseFold {
        blocks,
        usage,
        event_count,
        error: None,
    }
}

pub(super) fn fold_anthropic_sse(events: &[SseEvent]) -> ResponseFold {
    let mut blocks_by_index: std::collections::BTreeMap<usize, AnthBlock> = Default::default();
    let mut usage = ResponseUsage::default();
    let mut error: Option<String> = None;
    for event in events {
        match event_name(event) {
            Some("error") => error = error_from_event(event),
            Some("content_block_start") => anthropic_start_block(&mut blocks_by_index, event),
            Some("content_block_delta") => anthropic_apply_delta(&mut blocks_by_index, event),
            Some("message_delta") => anthropic_apply_message_delta(&mut usage, event),
            _ => {}
        }
    }
    anthropic_finish(blocks_by_index, usage, error, events.len())
}

// ---------- SSE folding: Chat ----------
