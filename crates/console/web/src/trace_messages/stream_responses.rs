//! Responses SSE folding.

use serde_json::Value;

use super::json::{nested_u64, pretty_json_str, str_field, u64_field};
use super::sse::{SseEvent, error_from_event, event_name};
use super::{
    BlockKind, ResponseFold, ResponseUsage, TraceRole, text_block, thinking_block, tool_call_block,
};

struct RespBlock {
    kind: BlockKind,
    text: String,
    name: Option<String>,
    id: Option<String>,
    args: String,
}

impl RespBlock {
    fn new(kind: BlockKind) -> Self {
        Self {
            kind,
            text: String::new(),
            name: None,
            id: None,
            args: String::new(),
        }
    }
}

fn responses_ensure(
    blocks_by_index: &mut std::collections::BTreeMap<usize, RespBlock>,
    order: &mut Vec<usize>,
    index: usize,
    kind: BlockKind,
) {
    blocks_by_index.entry(index).or_insert_with(|| {
        order.push(index);
        RespBlock::new(kind)
    });
}

fn responses_output_index(event: &SseEvent) -> usize {
    event
        .data
        .get("output_index")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize
}

fn responses_handle_added(
    blocks_by_index: &mut std::collections::BTreeMap<usize, RespBlock>,
    order: &mut Vec<usize>,
    event: &SseEvent,
) {
    let Some(item) = event.data.get("item") else {
        return;
    };
    let index = responses_output_index(event);
    match str_field(item, "type") {
        Some("message") => responses_ensure(blocks_by_index, order, index, BlockKind::Text),
        Some("function_call") => {
            responses_ensure(blocks_by_index, order, index, BlockKind::ToolCall);
            if let Some(block) = blocks_by_index.get_mut(&index) {
                block.name = str_field(item, "name").map(str::to_owned);
                block.id = str_field(item, "call_id").map(str::to_owned);
            }
        }
        Some("reasoning") => responses_ensure(blocks_by_index, order, index, BlockKind::Thinking),
        _ => {}
    }
}

fn responses_push_delta(
    blocks_by_index: &mut std::collections::BTreeMap<usize, RespBlock>,
    order: &mut Vec<usize>,
    event: &SseEvent,
    kind: BlockKind,
    to_args: bool,
) {
    let index = responses_output_index(event);
    responses_ensure(blocks_by_index, order, index, kind);
    let Some(delta) = str_field(&event.data, "delta") else {
        return;
    };
    let Some(block) = blocks_by_index.get_mut(&index) else {
        return;
    };
    if to_args {
        block.args.push_str(delta);
    } else {
        block.text.push_str(delta);
    }
}

fn responses_handle_done(
    blocks_by_index: &mut std::collections::BTreeMap<usize, RespBlock>,
    order: &mut Vec<usize>,
    event: &SseEvent,
) {
    let Some(item) = event.data.get("item") else {
        return;
    };
    if str_field(item, "type") != Some("function_call") {
        return;
    }
    let index = responses_output_index(event);
    responses_ensure(blocks_by_index, order, index, BlockKind::ToolCall);
    let Some(block) = blocks_by_index.get_mut(&index) else {
        return;
    };
    if block.args.is_empty()
        && let Some(args) = str_field(item, "arguments")
    {
        block.args.push_str(args);
    }
    if block.name.is_none() {
        block.name = str_field(item, "name").map(str::to_owned);
    }
    if block.id.is_none() {
        block.id = str_field(item, "call_id").map(str::to_owned);
    }
}

fn responses_apply_completed(usage: &mut ResponseUsage, event: &SseEvent) {
    let Some(response) = event.data.get("response") else {
        return;
    };
    if let Some(u) = response.get("usage") {
        if let Some(v) = u64_field(u, "input_tokens") {
            usage.input_tokens = Some(v);
        }
        if let Some(v) = u64_field(u, "output_tokens") {
            usage.output_tokens = Some(v);
        }
        if let Some(v) = nested_u64(u, "input_tokens_details", "cached_tokens") {
            usage.cache_read_tokens = Some(v);
        }
    }
    usage.stop_reason = str_field(response, "status").map(str::to_owned);
}

fn responses_finish(
    blocks_by_index: &mut std::collections::BTreeMap<usize, RespBlock>,
    order: Vec<usize>,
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
    let blocks = order
        .into_iter()
        .filter_map(|index| blocks_by_index.remove(&index))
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

pub(super) fn fold_responses_sse(events: &[SseEvent]) -> ResponseFold {
    let mut blocks_by_index: std::collections::BTreeMap<usize, RespBlock> = Default::default();
    let mut order: Vec<usize> = Vec::new();
    let mut usage = ResponseUsage::default();
    let mut error: Option<String> = None;
    for event in events {
        match event_name(event).unwrap_or("") {
            "response.output_item.added" => {
                responses_handle_added(&mut blocks_by_index, &mut order, event)
            }
            "response.output_text.delta" => responses_push_delta(
                &mut blocks_by_index,
                &mut order,
                event,
                BlockKind::Text,
                false,
            ),
            "response.function_call_arguments.delta" => responses_push_delta(
                &mut blocks_by_index,
                &mut order,
                event,
                BlockKind::ToolCall,
                true,
            ),
            "response.reasoning_summary_text.delta" => responses_push_delta(
                &mut blocks_by_index,
                &mut order,
                event,
                BlockKind::Thinking,
                false,
            ),
            "response.output_item.done" => {
                responses_handle_done(&mut blocks_by_index, &mut order, event)
            }
            "response.completed" => responses_apply_completed(&mut usage, event),
            "error" => error = error_from_event(event),
            _ => {}
        }
    }
    responses_finish(&mut blocks_by_index, order, usage, error, events.len())
}
