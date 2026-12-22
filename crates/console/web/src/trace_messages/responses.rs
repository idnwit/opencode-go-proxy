//! Responses request, tool, and JSON response reassembly.

use serde_json::Value;

use super::json::{
    arguments_from, array_items, join_texts, nested_u64, pretty_value, str_field, u64_field,
};
use super::{
    ResponseFold, ResponseUsage, TraceBlock, TraceRole, TraceToolDef, placeholder, text_block,
    thinking_block, tool_call_block, tool_def, tool_result_block,
};

pub(super) fn responses_tools(items: &[Value]) -> Vec<TraceToolDef> {
    items
        .iter()
        .filter_map(|item| {
            match str_field(item, "type") {
                Some("function") | None => {}
                _ => return None,
            }
            let name = str_field(item, "name")?.to_owned();
            Some(tool_def(
                name,
                str_field(item, "description"),
                item.get("parameters"),
            ))
        })
        .collect()
}

// ---------- small JSON helpers ----------

pub(super) fn responses_request(value: &Value) -> Option<Vec<TraceBlock>> {
    let mut blocks = Vec::new();
    let mut found = false;
    if let Some(instructions) = str_field(value, "instructions")
        && !instructions.is_empty()
    {
        found = true;
        blocks.push(text_block(TraceRole::System, instructions.to_owned()));
    }
    let input = value.get("input")?;
    if input.is_null() {
        return found.then_some(blocks);
    }
    match input {
        Value::String(text) => blocks.push(text_block(TraceRole::User, text.clone())),
        Value::Array(items) => {
            for item in items {
                responses_input_item(&mut blocks, item);
            }
        }
        _ => {}
    }
    Some(blocks)
}

fn responses_input_item(blocks: &mut Vec<TraceBlock>, item: &Value) {
    let kind = str_field(item, "type").unwrap_or("");
    match kind {
        "message" | "" if item.get("role").is_some() && item.get("content").is_some() => {
            let role = match str_field(item, "role") {
                Some("assistant") => TraceRole::Assistant,
                Some("system") | Some("developer") => TraceRole::System,
                _ => TraceRole::User,
            };
            responses_message_content(blocks, role, item.get("content"));
        }
        "function_call" => {
            blocks.push(tool_call_block(
                TraceRole::Assistant,
                str_field(item, "name").map(str::to_owned),
                str_field(item, "call_id").map(str::to_owned),
                arguments_from(item.get("arguments")),
            ));
        }
        "function_call_output" => {
            let text = match item.get("output") {
                Some(Value::String(text)) => text.clone(),
                Some(other) => pretty_value(other),
                None => String::new(),
            };
            blocks.push(tool_result_block(
                str_field(item, "call_id").map(str::to_owned),
                text,
            ));
        }
        "reasoning" => {
            blocks.push(thinking_block(TraceRole::Assistant, reasoning_text(item)));
        }
        "item_reference" => blocks.push(placeholder(TraceRole::User, "ItemReference")),
        "" => {}
        other => blocks.push(placeholder(TraceRole::User, other)),
    }
}

fn responses_message_content(
    blocks: &mut Vec<TraceBlock>,
    role: TraceRole,
    content: Option<&Value>,
) {
    match content {
        Some(Value::String(text)) => blocks.push(text_block(role, text.clone())),
        Some(Value::Array(parts)) => {
            for part in parts {
                push_responses_part(blocks, role, part);
            }
        }
        _ => {}
    }
}

fn push_responses_part(blocks: &mut Vec<TraceBlock>, role: TraceRole, part: &Value) {
    match str_field(part, "type") {
        Some("input_text") | Some("output_text") | Some("text") => {
            if let Some(text) = str_field(part, "text") {
                blocks.push(text_block(role, text.to_owned()));
            }
        }
        Some("input_image") => blocks.push(placeholder(role, "Image")),
        Some(other) => blocks.push(placeholder(role, other)),
        None => {}
    }
}

fn reasoning_text(item: &Value) -> String {
    if let Some(summary) = array_items(item, "summary") {
        let texts: Vec<&str> = summary
            .iter()
            .filter_map(|s| str_field(s, "text"))
            .collect();
        if !texts.is_empty() {
            return join_texts(texts);
        }
    }
    str_field(item, "text").unwrap_or_default().to_owned()
}

// ---------- response: non-streaming JSON ----------

pub(super) fn json_responses_response(value: &Value) -> Option<ResponseFold> {
    let output = array_items(value, "output")?;
    let mut blocks = Vec::new();
    for item in output {
        match str_field(item, "type") {
            Some("message") => {
                responses_message_content(&mut blocks, TraceRole::Assistant, item.get("content"))
            }
            Some("function_call") => {
                blocks.push(tool_call_block(
                    TraceRole::Assistant,
                    str_field(item, "name").map(str::to_owned),
                    str_field(item, "call_id").map(str::to_owned),
                    arguments_from(item.get("arguments")),
                ));
            }
            Some("reasoning") => {
                blocks.push(thinking_block(TraceRole::Assistant, reasoning_text(item)));
            }
            _ => {}
        }
    }
    let mut usage = ResponseUsage::default();
    if let Some(u) = value.get("usage") {
        usage.input_tokens = u64_field(u, "input_tokens");
        usage.output_tokens = u64_field(u, "output_tokens");
        usage.cache_read_tokens = nested_u64(u, "input_tokens_details", "cached_tokens");
    }
    usage.stop_reason = str_field(value, "status").map(str::to_owned);
    Some(ResponseFold {
        blocks,
        usage,
        event_count: 0,
        error: None,
    })
}

// ---------- SSE parsing ----------
