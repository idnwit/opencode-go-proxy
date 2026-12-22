//! Chat Completions request, tool, and JSON response reassembly.

use serde_json::Value;

use super::json::{array_items, join_texts, nested_u64, pretty_value, str_field, u64_field};
use super::{
    ResponseFold, ResponseUsage, TraceBlock, TraceRole, TraceToolDef, placeholder, text_block,
    thinking_block, tool_call_block, tool_def, tool_result_block,
};

pub(super) fn chat_tools(items: &[Value]) -> Vec<TraceToolDef> {
    items
        .iter()
        .filter_map(|item| {
            let function = item.get("function")?;
            let name = str_field(function, "name")?.to_owned();
            Some(tool_def(
                name,
                str_field(function, "description"),
                function.get("parameters"),
            ))
        })
        .collect()
}

pub(super) fn chat_request(value: &Value) -> Option<Vec<TraceBlock>> {
    let messages = array_items(value, "messages")?;
    let mut blocks = Vec::new();
    for message in messages {
        push_chat_message(&mut blocks, message);
    }
    Some(blocks)
}

fn push_chat_reasoning(blocks: &mut Vec<TraceBlock>, message: &Value) {
    if let Some(text) = str_field(message, "reasoning_content")
        && !text.is_empty()
    {
        blocks.push(thinking_block(TraceRole::Assistant, text.to_owned()));
    }
}

fn push_chat_message(blocks: &mut Vec<TraceBlock>, message: &Value) {
    match str_field(message, "role") {
        Some("system") => chat_content(blocks, TraceRole::System, message),
        Some("user") => chat_content(blocks, TraceRole::User, message),
        Some("assistant") => {
            push_chat_reasoning(blocks, message);
            chat_content(blocks, TraceRole::Assistant, message);
            push_chat_tool_calls(blocks, message);
        }
        Some("tool") | Some("function") => {
            blocks.push(tool_result_block(
                str_field(message, "tool_call_id").map(str::to_owned),
                chat_content_text(message.get("content")),
            ));
        }
        _ => {}
    }
}

fn push_chat_tool_calls(blocks: &mut Vec<TraceBlock>, message: &Value) {
    let Some(tool_calls) = array_items(message, "tool_calls") else {
        return;
    };
    for call in tool_calls {
        let function = call.get("function");
        blocks.push(tool_call_block(
            TraceRole::Assistant,
            function
                .and_then(|f| str_field(f, "name"))
                .map(str::to_owned),
            str_field(call, "id").map(str::to_owned),
            function.and_then(|f| f.get("arguments")).map(pretty_value),
        ));
    }
}

fn chat_content(blocks: &mut Vec<TraceBlock>, role: TraceRole, message: &Value) {
    match message.get("content") {
        Some(Value::String(text)) => blocks.push(text_block(role, text.clone())),
        Some(Value::Array(parts)) => {
            for part in parts {
                push_chat_part(blocks, role, part);
            }
        }
        _ => {}
    }
}

fn push_chat_part(blocks: &mut Vec<TraceBlock>, role: TraceRole, part: &Value) {
    match str_field(part, "type") {
        Some("text") => {
            if let Some(text) = str_field(part, "text") {
                blocks.push(text_block(role, text.to_owned()));
            }
        }
        Some("image_url") => blocks.push(placeholder(role, "Image")),
        Some(other) => blocks.push(placeholder(role, other)),
        None => {}
    }
}

fn chat_content_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => {
            let texts: Vec<&str> = parts
                .iter()
                .filter(|p| str_field(p, "type") == Some("text"))
                .filter_map(|p| str_field(p, "text"))
                .collect();
            join_texts(texts)
        }
        _ => String::new(),
    }
}

// ---------- request: Responses ----------

pub(super) fn json_chat_response(value: &Value) -> Option<ResponseFold> {
    let choices = array_items(value, "choices")?;
    let message = choices.first()?.get("message")?;
    let mut blocks = Vec::new();
    push_chat_reasoning(&mut blocks, message);
    match message.get("content") {
        Some(Value::String(text)) if !text.is_empty() => {
            blocks.push(text_block(TraceRole::Assistant, text.clone()));
        }
        Some(Value::Array(parts)) => {
            for part in parts {
                if str_field(part, "type") == Some("text")
                    && let Some(text) = str_field(part, "text")
                {
                    blocks.push(text_block(TraceRole::Assistant, text.to_owned()));
                }
            }
        }
        _ => {}
    }
    if let Some(tool_calls) = array_items(message, "tool_calls") {
        for call in tool_calls {
            let function = call.get("function");
            blocks.push(tool_call_block(
                TraceRole::Assistant,
                function
                    .and_then(|f| str_field(f, "name"))
                    .map(str::to_owned),
                str_field(call, "id").map(str::to_owned),
                function.and_then(|f| f.get("arguments")).map(pretty_value),
            ));
        }
    }
    let mut usage = ResponseUsage {
        stop_reason: choices
            .first()
            .and_then(|c| str_field(c, "finish_reason"))
            .map(str::to_owned),
        ..Default::default()
    };
    if let Some(u) = value.get("usage") {
        usage.input_tokens = u64_field(u, "prompt_tokens");
        usage.output_tokens = u64_field(u, "completion_tokens");
        usage.cache_read_tokens = nested_u64(u, "prompt_tokens_details", "cached_tokens");
    }
    Some(ResponseFold {
        blocks,
        usage,
        event_count: 0,
        error: None,
    })
}
