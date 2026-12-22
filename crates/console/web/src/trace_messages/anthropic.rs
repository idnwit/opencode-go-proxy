//! Anthropic Messages request, tool, and JSON response reassembly.

use serde_json::Value;

use super::json::{arguments_from, array_items, join_texts, str_field, u64_field};
use super::{
    ResponseFold, ResponseUsage, TraceBlock, TraceRole, TraceToolDef, placeholder, text_block,
    thinking_block, tool_call_block, tool_def, tool_result_block,
};

pub(super) fn anthropic_tools(items: &[Value]) -> Vec<TraceToolDef> {
    items
        .iter()
        .filter_map(|item| {
            let name = str_field(item, "name")?.to_owned();
            Some(tool_def(
                name,
                str_field(item, "description"),
                item.get("input_schema"),
            ))
        })
        .collect()
}

pub(super) fn anthropic_request(value: &Value) -> Option<Vec<TraceBlock>> {
    let mut blocks = Vec::new();
    let mut found = false;
    if let Some(system) = value.get("system")
        && !system.is_null()
    {
        found = true;
        match system {
            Value::String(text) if !text.is_empty() => {
                blocks.push(text_block(TraceRole::System, text.clone()));
            }
            Value::Array(items) => {
                let texts: Vec<&str> = items
                    .iter()
                    .filter(|b| str_field(b, "type") == Some("text"))
                    .filter_map(|b| str_field(b, "text"))
                    .collect();
                if !texts.is_empty() {
                    blocks.push(text_block(TraceRole::System, texts.join("\n")));
                }
            }
            _ => {}
        }
    }
    let Some(messages) = array_items(value, "messages") else {
        return found.then_some(blocks);
    };
    for message in messages {
        let role = match str_field(message, "role") {
            Some("user") => TraceRole::User,
            Some("assistant") => TraceRole::Assistant,
            _ => continue,
        };
        anthropic_message_content(&mut blocks, role, message);
    }
    found.then_some(blocks)
}

fn anthropic_message_content(blocks: &mut Vec<TraceBlock>, role: TraceRole, message: &Value) {
    match message.get("content") {
        Some(Value::String(text)) => blocks.push(text_block(role, text.clone())),
        Some(Value::Array(items)) => {
            for item in items {
                push_anthropic_item(blocks, role, item);
            }
        }
        _ => {}
    }
}

fn push_anthropic_item(blocks: &mut Vec<TraceBlock>, role: TraceRole, item: &Value) {
    match str_field(item, "type") {
        Some("text") => {
            if let Some(text) = str_field(item, "text") {
                blocks.push(text_block(role, text.to_owned()));
            }
        }
        Some("tool_use") => {
            blocks.push(tool_call_block(
                role,
                str_field(item, "name").map(str::to_owned),
                str_field(item, "id").map(str::to_owned),
                arguments_from(item.get("input")),
            ));
        }
        Some("tool_result") => {
            blocks.push(tool_result_block(
                str_field(item, "tool_use_id").map(str::to_owned),
                tool_result_text(item.get("content")),
            ));
        }
        Some("thinking") | Some("redacted_thinking") => {
            blocks.push(thinking_block(
                role,
                str_field(item, "thinking").unwrap_or_default().to_owned(),
            ));
        }
        Some("image") => blocks.push(placeholder(role, "Image")),
        Some("document") => blocks.push(placeholder(role, "Document")),
        Some(other) => blocks.push(placeholder(role, other)),
        None => {}
    }
}

fn tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => {
            let parts: Vec<&str> = items
                .iter()
                .filter(|b| str_field(b, "type") == Some("text"))
                .filter_map(|b| str_field(b, "text"))
                .collect();
            join_texts(parts)
        }
        _ => String::new(),
    }
}

// ---------- request: Chat Completions ----------

pub(super) fn json_anthropic_response(value: &Value) -> Option<ResponseFold> {
    let content = array_items(value, "content")?;
    let mut blocks = Vec::new();
    for item in content {
        match str_field(item, "type") {
            Some("text") => {
                if let Some(text) = str_field(item, "text") {
                    blocks.push(text_block(TraceRole::Assistant, text.to_owned()));
                }
            }
            Some("thinking") | Some("redacted_thinking") => {
                blocks.push(thinking_block(
                    TraceRole::Assistant,
                    str_field(item, "thinking").unwrap_or_default().to_owned(),
                ));
            }
            Some("tool_use") => {
                blocks.push(tool_call_block(
                    TraceRole::Assistant,
                    str_field(item, "name").map(str::to_owned),
                    str_field(item, "id").map(str::to_owned),
                    arguments_from(item.get("input")),
                ));
            }
            _ => {}
        }
    }
    let mut usage = ResponseUsage::default();
    if let Some(u) = value.get("usage") {
        usage.input_tokens = u64_field(u, "input_tokens");
        usage.output_tokens = u64_field(u, "output_tokens");
        usage.cache_read_tokens = u64_field(u, "cache_read_input_tokens");
        usage.cache_write_tokens = u64_field(u, "cache_creation_input_tokens");
    }
    usage.stop_reason = str_field(value, "stop_reason").map(str::to_owned);
    Some(ResponseFold {
        blocks,
        usage,
        event_count: 0,
        error: None,
    })
}
