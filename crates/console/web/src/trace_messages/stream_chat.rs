//! Chat Completions SSE folding.

use serde_json::Value;

use super::json::{array_items, nested_u64, pretty_json_str, str_field, u64_field};
use super::sse::{SseEvent, error_from_event, event_name};
use super::{
    ResponseFold, ResponseUsage, TraceBlock, TraceRole, text_block, thinking_block, tool_call_block,
};

#[derive(Default)]
struct ChatTool {
    id: Option<String>,
    name: Option<String>,
    args: String,
}

fn chat_apply_usage(usage: &mut ResponseUsage, event: &SseEvent) {
    let Some(u) = event.data.get("usage") else {
        return;
    };
    if let Some(v) = u64_field(u, "prompt_tokens") {
        usage.input_tokens = Some(v);
    }
    if let Some(v) = u64_field(u, "completion_tokens") {
        usage.output_tokens = Some(v);
    }
    if let Some(v) = nested_u64(u, "prompt_tokens_details", "cached_tokens") {
        usage.cache_read_tokens = Some(v);
    }
}

enum ChatSegment {
    Text(String),
    Reasoning(String),
    Tool(usize),
}

fn push_chat_text(segments: &mut Vec<ChatSegment>, piece: &str) {
    if let Some(ChatSegment::Text(text)) = segments.last_mut() {
        text.push_str(piece);
    } else {
        segments.push(ChatSegment::Text(piece.to_owned()));
    }
}

fn push_chat_reasoning_segment(segments: &mut Vec<ChatSegment>, piece: &str) {
    if let Some(ChatSegment::Reasoning(text)) = segments.last_mut() {
        text.push_str(piece);
    } else {
        segments.push(ChatSegment::Reasoning(piece.to_owned()));
    }
}

fn chat_tool_entry<'a>(
    tools: &'a mut std::collections::BTreeMap<usize, ChatTool>,
    segments: &mut Vec<ChatSegment>,
    index: usize,
) -> &'a mut ChatTool {
    if !tools.contains_key(&index)
        && !segments
            .iter()
            .any(|s| matches!(s, ChatSegment::Tool(i) if *i == index))
    {
        segments.push(ChatSegment::Tool(index));
    }
    tools.entry(index).or_default()
}

fn chat_apply_tool_call(
    tools: &mut std::collections::BTreeMap<usize, ChatTool>,
    segments: &mut Vec<ChatSegment>,
    call: &Value,
) {
    let index = call.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    let entry = chat_tool_entry(tools, segments, index);
    if entry.id.is_none() {
        entry.id = str_field(call, "id").map(str::to_owned);
    }
    let Some(function) = call.get("function") else {
        return;
    };
    if entry.name.is_none() {
        entry.name = str_field(function, "name").map(str::to_owned);
    }
    if let Some(args) = str_field(function, "arguments") {
        entry.args.push_str(args);
    }
}

fn chat_apply_tool_calls(
    tools: &mut std::collections::BTreeMap<usize, ChatTool>,
    segments: &mut Vec<ChatSegment>,
    delta: &Value,
) {
    let Some(calls) = array_items(delta, "tool_calls") else {
        return;
    };
    for call in calls {
        chat_apply_tool_call(tools, segments, call);
    }
}

fn chat_apply_choice(
    segments: &mut Vec<ChatSegment>,
    tools: &mut std::collections::BTreeMap<usize, ChatTool>,
    usage: &mut ResponseUsage,
    choice: &Value,
) {
    if let Some(reason) = str_field(choice, "finish_reason") {
        usage.stop_reason = Some(reason.to_owned());
    }
    let Some(delta) = choice.get("delta") else {
        return;
    };
    if let Some(piece) = str_field(delta, "content") {
        push_chat_text(segments, piece);
    }
    if let Some(piece) = str_field(delta, "reasoning_content") {
        push_chat_reasoning_segment(segments, piece);
    }
    chat_apply_tool_calls(tools, segments, delta);
}

fn chat_segment_block(
    segment: ChatSegment,
    tools: &std::collections::BTreeMap<usize, ChatTool>,
) -> Option<TraceBlock> {
    match segment {
        ChatSegment::Text(text) if !text.is_empty() => Some(text_block(TraceRole::Assistant, text)),
        ChatSegment::Reasoning(text) if !text.is_empty() => {
            Some(thinking_block(TraceRole::Assistant, text))
        }
        ChatSegment::Tool(index) => tools.get(&index).map(|tool| {
            tool_call_block(
                TraceRole::Assistant,
                tool.name.clone(),
                tool.id.clone(),
                (!tool.args.is_empty()).then(|| pretty_json_str(&tool.args)),
            )
        }),
        _ => None,
    }
}

fn chat_finish(
    segments: Vec<ChatSegment>,
    tools: std::collections::BTreeMap<usize, ChatTool>,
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
    let blocks = segments
        .into_iter()
        .filter_map(|segment| chat_segment_block(segment, &tools))
        .collect();
    ResponseFold {
        blocks,
        usage,
        event_count,
        error: None,
    }
}

pub(super) fn fold_chat_sse(events: &[SseEvent]) -> ResponseFold {
    let mut segments: Vec<ChatSegment> = Vec::new();
    let mut tools: std::collections::BTreeMap<usize, ChatTool> = Default::default();
    let mut usage = ResponseUsage::default();
    let mut error: Option<String> = None;
    for event in events {
        if event_name(event) == Some("error") {
            error = error_from_event(event);
            continue;
        }
        chat_apply_usage(&mut usage, event);
        let Some(choices) = array_items(&event.data, "choices") else {
            continue;
        };
        for choice in choices {
            chat_apply_choice(&mut segments, &mut tools, &mut usage, choice);
        }
    }
    chat_finish(segments, tools, usage, error, events.len())
}

// ---------- SSE folding: Responses ----------
