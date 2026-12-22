//! Anthropic Messages → Chat Completions request conversion.

use serde_json::{Map, Value, json};

use crate::TranslateError;
use crate::request::{copy_anthropic_stop_sequences, copy_string_field, insert_stream_usage};

pub(crate) fn anthropic_to_chat(input: &Map<String, Value>) -> Result<Value, TranslateError> {
    let mut out = Map::new();
    copy_string_field(input, &mut out, "model")?;
    copy_anthropic_fields(input, &mut out);
    copy_anthropic_stop_sequences(input, &mut out)?;
    apply_anthropic_thinking(input, &mut out)?;
    apply_anthropic_output_config(input, &mut out)?;
    out.insert(
        "messages".to_owned(),
        Value::Array(anthropic_messages(input)?),
    );
    insert_anthropic_tools(input, &mut out)?;
    insert_anthropic_tool_choice(input, &mut out)?;
    insert_stream_usage(&mut out);
    Ok(Value::Object(out))
}

fn copy_anthropic_fields(input: &Map<String, Value>, out: &mut Map<String, Value>) {
    for field in [
        "max_tokens",
        "temperature",
        "top_p",
        "top_k",
        "seed",
        "stream",
        "metadata",
    ] {
        if let Some(value) = input.get(field) {
            out.insert(field.to_owned(), value.clone());
        }
    }
}

fn apply_anthropic_thinking(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<(), TranslateError> {
    let Some(thinking) = input.get("thinking").filter(|value| !value.is_null()) else {
        return Ok(());
    };
    match thinking.get("type").and_then(Value::as_str) {
        // ninfer exposes effort levels rather than Anthropic token
        // budgets. Enabled and adaptive thinking map to the strongest
        // local hint; the model-decides nuance and exact budget remain
        // adapter approximations (spec 09 semantic gaps rule 2).
        Some("enabled" | "adaptive") => {
            out.insert(
                "reasoning_effort".to_owned(),
                Value::String("high".to_owned()),
            );
            Ok(())
        }
        _ => Err(TranslateError::UnsupportedCapability),
    }
}

fn apply_anthropic_output_config(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<(), TranslateError> {
    let Some(effort) = input
        .get("output_config")
        .and_then(|config| config.get("effort"))
        .filter(|value| !value.is_null())
    else {
        return Ok(());
    };
    match effort.as_str() {
        Some(level @ ("low" | "medium" | "high")) => {
            out.insert(
                "reasoning_effort".to_owned(),
                Value::String(level.to_owned()),
            );
            Ok(())
        }
        Some(_) => Err(TranslateError::UnsupportedCapability),
        None => Err(TranslateError::InvalidRequest),
    }
}

fn anthropic_messages(input: &Map<String, Value>) -> Result<Vec<Value>, TranslateError> {
    let mut messages = Vec::new();
    if let Some(system) = input.get("system") {
        let text = anthropic_system_text(system)?;
        if !text.is_empty() {
            messages.push(json!({"role":"system","content":text}));
        }
    }
    let input_messages = input
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(TranslateError::InvalidRequest)?;
    for message in input_messages {
        messages.extend(anthropic_message(message)?);
    }
    if messages.is_empty() {
        return Err(TranslateError::InvalidRequest);
    }
    Ok(messages)
}

fn anthropic_system_text(system: &Value) -> Result<String, TranslateError> {
    match system {
        Value::String(text) => Ok(text.clone()),
        Value::Array(blocks) => Ok(blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n")),
        _ => Err(TranslateError::InvalidRequest),
    }
}

fn insert_anthropic_tools(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<(), TranslateError> {
    let Some(tools) = input.get("tools").and_then(Value::as_array) else {
        return Ok(());
    };
    out.insert(
        "tools".to_owned(),
        Value::Array(
            tools
                .iter()
                .map(anthropic_tool)
                .collect::<Result<Vec<_>, _>>()?,
        ),
    );
    Ok(())
}

fn insert_anthropic_tool_choice(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<(), TranslateError> {
    let Some(choice) = input.get("tool_choice") else {
        return Ok(());
    };
    out.insert("tool_choice".to_owned(), anthropic_tool_choice(choice)?);
    if let Some(disable_parallel) = choice
        .get("disable_parallel_tool_use")
        .and_then(Value::as_bool)
    {
        out.insert(
            "parallel_tool_calls".to_owned(),
            Value::Bool(!disable_parallel),
        );
    }
    Ok(())
}

fn anthropic_message(message: &Value) -> Result<Vec<Value>, TranslateError> {
    let object = message.as_object().ok_or(TranslateError::InvalidRequest)?;
    let role = object
        .get("role")
        .and_then(Value::as_str)
        .ok_or(TranslateError::InvalidRequest)?;
    let content = object
        .get("content")
        .ok_or(TranslateError::InvalidRequest)?;
    if let Some(text) = content.as_str() {
        return Ok(vec![json!({"role":role,"content":text})]);
    }
    let blocks = content.as_array().ok_or(TranslateError::InvalidRequest)?;
    let mut out = Vec::new();
    let mut parts = Vec::new();
    let mut tool_calls = Vec::new();
    let mut reasoning = String::new();

    fn flush(
        out: &mut Vec<Value>,
        role: &str,
        parts: &mut Vec<Value>,
        tool_calls: &mut Vec<Value>,
        reasoning: &mut String,
    ) {
        if parts.is_empty() && tool_calls.is_empty() && reasoning.is_empty() {
            return;
        }
        let mut message = Map::new();
        message.insert("role".to_owned(), Value::String(role.to_owned()));
        if !parts.is_empty() {
            message.insert("content".to_owned(), Value::Array(std::mem::take(parts)));
        } else if !reasoning.is_empty() {
            message.insert("content".to_owned(), Value::String(String::new()));
        }
        if !reasoning.is_empty() {
            message.insert(
                "reasoning_content".to_owned(),
                Value::String(std::mem::take(reasoning)),
            );
        }
        if !tool_calls.is_empty() {
            message.insert(
                "tool_calls".to_owned(),
                Value::Array(std::mem::take(tool_calls)),
            );
        }
        out.push(Value::Object(message));
    }

    for block in blocks {
        let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => {
                let text = block
                    .get("text")
                    .and_then(Value::as_str)
                    .ok_or(TranslateError::InvalidRequest)?;
                parts.push(json!({"type":"text","text":text}));
            }
            "image" => parts.push(anthropic_image(block)?),
            "tool_use" if role == "assistant" => {
                let input = block.get("input").cloned().unwrap_or_else(|| json!({}));
                let arguments =
                    serde_json::to_string(&input).map_err(|_| TranslateError::InvalidRequest)?;
                tool_calls.push(json!({
                    "id": block.get("id").and_then(Value::as_str).ok_or(TranslateError::InvalidRequest)?,
                    "type":"function",
                    "function":{
                        "name": block.get("name").and_then(Value::as_str).ok_or(TranslateError::InvalidRequest)?,
                        "arguments": arguments,
                    }
                }));
            }
            "tool_result" if role == "user" => {
                flush(&mut out, role, &mut parts, &mut tool_calls, &mut reasoning);
                out.push(json!({
                    "role":"tool",
                    "tool_call_id": block.get("tool_use_id").and_then(Value::as_str).ok_or(TranslateError::InvalidRequest)?,
                    "content": tool_result_text(block.get("content")),
                }));
            }
            "thinking" if role == "assistant" => {
                if let Some(text) = block.get("thinking").and_then(Value::as_str) {
                    if !reasoning.is_empty() && !text.is_empty() {
                        reasoning.push('\n');
                    }
                    reasoning.push_str(text);
                }
            }
            // Redacted thinking, citations, and server-side blocks have no
            // truthful chat representation and are ignorable for forward
            // translation (`09-protocol-translation.md` semantic gaps).
            "thinking" | "redacted_thinking" | "citation" => {}
            "server_tool_use" | "mcp_tool_use" => {}
            // Results of server-side tools, such as `web_search_tool_result`.
            result if result.ends_with("_tool_result") => {}
            // Typeless blocks stay ignorable, as in the Responses direction.
            "" => {}
            // Audio, documents, and unknown content carry meaning the chat
            // target cannot represent; dropping them would answer a different
            // request (spec 09 target rules 2 and 3).
            _ => return Err(TranslateError::UnsupportedCapability),
        }
    }
    flush(&mut out, role, &mut parts, &mut tool_calls, &mut reasoning);
    if out.is_empty() {
        return Err(TranslateError::InvalidRequest);
    }
    Ok(out)
}

fn anthropic_image(block: &Value) -> Result<Value, TranslateError> {
    let source = block.get("source").ok_or(TranslateError::InvalidRequest)?;
    if source.get("type").and_then(Value::as_str) == Some("base64") {
        let media = source
            .get("media_type")
            .and_then(Value::as_str)
            .ok_or(TranslateError::InvalidRequest)?;
        let data = source
            .get("data")
            .and_then(Value::as_str)
            .ok_or(TranslateError::InvalidRequest)?;
        return Ok(
            json!({"type":"image_url","image_url":{"url":format!("data:{media};base64,{data}")}}),
        );
    }
    // The target accepts inline data URLs only (spec 09 target rule 2).
    match source.get("url").and_then(Value::as_str) {
        Some(url) if url.starts_with("data:") => {
            Ok(json!({"type":"image_url","image_url":{"url":url}}))
        }
        _ => Err(TranslateError::UnsupportedCapability),
    }
}

fn tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| block.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("\n"),
        Some(value) => value.to_string(),
        None => String::new(),
    }
}

fn anthropic_tool(tool: &Value) -> Result<Value, TranslateError> {
    if matches!(
        tool.get("type").and_then(Value::as_str),
        Some(kind) if kind != "custom"
    ) {
        return Err(TranslateError::UnsupportedCapability);
    }
    Ok(json!({
        "type":"function",
        "function":{
            "name": tool.get("name").cloned().unwrap_or(Value::Null),
            "description": tool.get("description").cloned().unwrap_or(Value::Null),
            "parameters": tool.get("input_schema").cloned().unwrap_or_else(|| json!({})),
        }
    }))
}

fn anthropic_tool_choice(choice: &Value) -> Result<Value, TranslateError> {
    match choice.get("type").and_then(Value::as_str) {
        Some("auto") => Ok(Value::String("auto".to_owned())),
        Some("none") => Ok(Value::String("none".to_owned())),
        Some("any") => Ok(Value::String("required".to_owned())),
        Some("tool") => Ok(
            json!({"type":"function","function":{"name":choice.get("name").cloned().unwrap_or(Value::Null)}}),
        ),
        _ => Err(TranslateError::UnsupportedCapability),
    }
}
