//! OpenAI Responses → Chat Completions request conversion.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::TranslateError;
use crate::request::{copy_openai_stop, copy_string_field, insert_stream_usage, string_or_json};

pub(crate) fn responses_to_chat(input: &Map<String, Value>) -> Result<Value, TranslateError> {
    validate_responses_request(input)?;
    let mut out = Map::new();
    copy_string_field(input, &mut out, "model")?;
    copy_responses_fields(input, &mut out);
    copy_openai_stop(input, &mut out)?;
    let namespace_tools = insert_responses_tools(input, &mut out)?;
    out.insert(
        "messages".to_owned(),
        Value::Array(responses_messages(input, &namespace_tools)?),
    );
    if let Some(choice) = input.get("tool_choice") {
        out.insert(
            "tool_choice".to_owned(),
            responses_tool_choice(choice, &namespace_tools)?,
        );
    }
    insert_stream_usage(&mut out);
    Ok(Value::Object(out))
}

fn validate_responses_request(input: &Map<String, Value>) -> Result<(), TranslateError> {
    if input
        .get("previous_response_id")
        .is_some_and(|v| !v.is_null())
        || input.get("conversation").is_some_and(|v| !v.is_null())
    {
        return Err(TranslateError::UnsupportedCapability);
    }
    if input
        .get("modalities")
        .and_then(Value::as_array)
        .is_some_and(|modalities| modalities.iter().any(|m| m.as_str() == Some("audio")))
        || input.get("audio").is_some_and(|audio| !audio.is_null())
    {
        return Err(TranslateError::UnsupportedCapability);
    }
    if input
        .get("text")
        .and_then(|text| text.get("format"))
        .and_then(|format| format.get("type"))
        .and_then(Value::as_str)
        .is_some_and(|kind| kind != "text")
    {
        return Err(TranslateError::UnsupportedCapability);
    }
    Ok(())
}

fn copy_responses_fields(input: &Map<String, Value>, out: &mut Map<String, Value>) {
    for (from, to) in [
        ("max_output_tokens", "max_tokens"),
        ("max_completion_tokens", "max_completion_tokens"),
    ] {
        if let Some(value) = input.get(from) {
            out.insert(to.to_owned(), value.clone());
        }
    }
    for field in [
        "temperature",
        "top_p",
        "seed",
        "stream",
        "store",
        "metadata",
        "modalities",
        "audio",
        "parallel_tool_calls",
    ] {
        if let Some(value) = input.get(field) {
            out.insert(field.to_owned(), value.clone());
        }
    }
    if let Some(effort) = input
        .get("reasoning")
        .and_then(|r| r.get("effort"))
        .and_then(Value::as_str)
    {
        out.insert(
            "reasoning_effort".to_owned(),
            Value::String(effort.to_owned()),
        );
    }
}

fn responses_messages(
    input: &Map<String, Value>,
    namespace_tools: &NamespaceToolMap,
) -> Result<Vec<Value>, TranslateError> {
    let mut messages = Vec::new();
    let mut pending_reasoning = String::new();
    if let Some(instructions) = input.get("instructions").and_then(Value::as_str)
        && !instructions.is_empty()
    {
        messages.push(json!({"role":"system","content":instructions}));
    }
    match input.get("input").ok_or(TranslateError::InvalidRequest)? {
        Value::String(text) => messages.push(json!({"role":"user","content":text})),
        Value::Array(items) => {
            for item in items {
                if item.get("type").and_then(Value::as_str) == Some("reasoning") {
                    append_reasoning_item(&mut pending_reasoning, item);
                    continue;
                }
                responses_item(item, &mut messages, &mut pending_reasoning, namespace_tools)?;
            }
            flush_pending_reasoning(&mut messages, &mut pending_reasoning);
        }
        _ => return Err(TranslateError::InvalidRequest),
    }
    if messages.is_empty() {
        return Err(TranslateError::InvalidRequest);
    }
    Ok(messages)
}

fn insert_responses_tools(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<NamespaceToolMap, TranslateError> {
    let Some(tools) = input.get("tools").and_then(Value::as_array) else {
        return Ok(NamespaceToolMap::default());
    };
    let (converted, namespaces) = convert_responses_tools(tools)?;
    out.insert("tools".to_owned(), Value::Array(converted));
    Ok(namespaces)
}

fn responses_item(
    item: &Value,
    messages: &mut Vec<Value>,
    pending_reasoning: &mut String,
    namespace_tools: &NamespaceToolMap,
) -> Result<(), TranslateError> {
    let kind = item.get("type").and_then(Value::as_str);
    if kind == Some("function_call") {
        let arguments = item
            .get("arguments")
            .and_then(Value::as_str)
            .unwrap_or("{}")
            .to_owned();
        let mut message = json!({
            "role":"assistant",
            "tool_calls":[{
                "id": item.get("call_id").or_else(|| item.get("id")).and_then(Value::as_str).ok_or(TranslateError::InvalidRequest)?,
                "type":"function",
                "function":{"name":responses_call_name(item, namespace_tools)?,"arguments":arguments}
            }]
        });
        attach_pending_reasoning(&mut message, pending_reasoning);
        messages.push(message);
        return Ok(());
    }
    if kind == Some("function_call_output") {
        messages.push(json!({
            "role":"tool",
            "tool_call_id":item.get("call_id").and_then(Value::as_str).ok_or(TranslateError::InvalidRequest)?,
            "content":item.get("output").map(string_or_json).ok_or(TranslateError::InvalidRequest)?,
        }));
        return Ok(());
    }
    let role = item
        .get("role")
        .and_then(Value::as_str)
        .ok_or(TranslateError::InvalidRequest)?;
    // ninfer-rs Chat template rejects `developer`; privileged instructions
    // ride as `system` (spec 09, Chat Completions as target rule 1).
    let role = if role == "developer" { "system" } else { role };
    let content = item.get("content").ok_or(TranslateError::InvalidRequest)?;
    if let Some(text) = content.as_str() {
        let mut message = json!({"role":role,"content":text});
        if role == "assistant" {
            attach_pending_reasoning(&mut message, pending_reasoning);
        }
        messages.push(message);
        return Ok(());
    }
    let mut parts = Vec::new();
    for part in content
        .as_array()
        .ok_or(TranslateError::InvalidRequest)?
        .iter()
    {
        if let Some(part) = responses_content_part(part)? {
            parts.push(part);
        }
    }
    if parts.is_empty() {
        return Ok(());
    }
    let mut message = json!({"role":role,"content":parts});
    if role == "assistant" {
        attach_pending_reasoning(&mut message, pending_reasoning);
    }
    messages.push(message);
    Ok(())
}

fn append_reasoning_item(pending: &mut String, item: &Value) {
    let mut append = |text: &str| {
        if !pending.is_empty() && !text.is_empty() {
            pending.push('\n');
        }
        pending.push_str(text);
    };
    for part in item
        .get("summary")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            append(text);
        }
    }
    for part in item
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(text) = part.get("text").and_then(Value::as_str) {
            append(text);
        }
    }
}

fn attach_pending_reasoning(message: &mut Value, pending: &mut String) {
    if pending.is_empty() {
        return;
    }
    message["reasoning_content"] = Value::String(std::mem::take(pending));
}

fn flush_pending_reasoning(messages: &mut Vec<Value>, pending: &mut String) {
    if pending.is_empty() {
        return;
    }
    messages.push(json!({
        "role":"assistant",
        "content":"",
        "reasoning_content":std::mem::take(pending),
    }));
}

fn responses_content_part(part: &Value) -> Result<Option<Value>, TranslateError> {
    match part.get("type").and_then(Value::as_str) {
        Some("input_text") | Some("output_text") | Some("text") => Ok(Some(json!({
            "type":"text",
            "text":part.get("text").cloned().unwrap_or(Value::Null),
        }))),
        Some("input_image") => {
            let url = part
                .get("image_url")
                .map(|value| match value {
                    Value::String(url) => url.clone(),
                    other => other
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned(),
                })
                .unwrap_or_default();
            if !url.starts_with("data:") {
                return Err(TranslateError::UnsupportedCapability);
            }
            Ok(Some(json!({"type":"image_url","image_url":{"url":url}})))
        }
        Some("input_audio") => Ok(Some(json!({
            "type":"input_audio",
            "input_audio":part.get("input_audio").cloned().unwrap_or(Value::Null),
        }))),
        Some(_) => Err(TranslateError::UnsupportedCapability),
        None => Ok(None),
    }
}

/// Bidirectional names for one Responses request. Chat Completions has only
/// a flat function namespace; expansion uses deterministic collision-free
/// names upstream and restores `namespace` in downstream output items.
#[derive(Clone, Default)]
pub(crate) struct NamespaceToolMap {
    by_flattened: BTreeMap<String, (String, String)>,
    by_qualified: BTreeMap<(String, String), String>,
}

impl NamespaceToolMap {
    pub(crate) fn split_flattened(&self, flattened: &str) -> (String, Option<String>) {
        self.by_flattened
            .get(flattened)
            .map(|(namespace, name)| (name.clone(), Some(namespace.clone())))
            .unwrap_or_else(|| (flattened.to_owned(), None))
    }

    fn flattened(&self, namespace: &str, name: &str) -> Option<&str> {
        self.by_qualified
            .get(&(namespace.to_owned(), name.to_owned()))
            .map(String::as_str)
    }
}

pub(crate) fn namespace_map_from_value(tools: &Value) -> Result<NamespaceToolMap, TranslateError> {
    let tools = tools.as_array().ok_or(TranslateError::InvalidRequest)?;
    convert_responses_tools(tools).map(|(_, namespaces)| namespaces)
}

fn convert_responses_tools(
    tools: &[Value],
) -> Result<(Vec<Value>, NamespaceToolMap), TranslateError> {
    let mut direct_names = BTreeSet::new();
    for tool in tools {
        if tool.get("type").and_then(Value::as_str) == Some("function") {
            let name = tool_name(tool)?;
            if !direct_names.insert(name.to_owned()) {
                return Err(TranslateError::InvalidRequest);
            }
        }
    }

    let mut used = direct_names;
    let mut converted = Vec::new();
    let mut namespaces = NamespaceToolMap::default();
    for tool in tools {
        match tool.get("type").and_then(Value::as_str) {
            Some("function") => converted.push(chat_function_tool(tool, tool_name(tool)?, None)?),
            Some("namespace") => {
                expand_namespace(tool, &mut used, &mut converted, &mut namespaces)?
            }
            Some(_) => return Err(TranslateError::UnsupportedCapability),
            None => return Err(TranslateError::InvalidRequest),
        }
    }
    Ok((converted, namespaces))
}

fn expand_namespace(
    namespace_tool: &Value,
    used: &mut BTreeSet<String>,
    converted: &mut Vec<Value>,
    namespaces: &mut NamespaceToolMap,
) -> Result<(), TranslateError> {
    let namespace = namespace_tool
        .get("name")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or(TranslateError::InvalidRequest)?;
    let namespace_description = namespace_tool
        .get("description")
        .and_then(Value::as_str)
        .unwrap_or("");
    let nested = namespace_tool
        .get("tools")
        .and_then(Value::as_array)
        .ok_or(TranslateError::InvalidRequest)?;
    for tool in nested {
        if tool.get("type").and_then(Value::as_str) != Some("function") {
            return Err(TranslateError::UnsupportedCapability);
        }
        let name = tool_name(tool)?;
        let flattened = allocate_flattened_name(namespace, name, used);
        if namespaces
            .by_qualified
            .insert((namespace.to_owned(), name.to_owned()), flattened.clone())
            .is_some()
        {
            return Err(TranslateError::InvalidRequest);
        }
        namespaces
            .by_flattened
            .insert(flattened.clone(), (namespace.to_owned(), name.to_owned()));
        converted.push(chat_function_tool(
            tool,
            &flattened,
            Some(namespace_description),
        )?);
    }
    Ok(())
}

fn allocate_flattened_name(namespace: &str, name: &str, used: &mut BTreeSet<String>) -> String {
    let base = format!("{namespace}__{name}");
    for index in 0usize.. {
        let candidate = if index == 0 {
            bounded_tool_name(&base)
        } else {
            bounded_tool_name(&format!("{base}__{index}"))
        };
        if used.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!()
}

fn bounded_tool_name(name: &str) -> String {
    const MAX: usize = 64;
    if name.len() <= MAX {
        return name.to_owned();
    }
    let suffix = format!("__{:016x}", stable_hash(name));
    let prefix_len = MAX - suffix.len();
    let prefix: String = name.chars().take(prefix_len).collect();
    format!("{prefix}{suffix}")
}

fn stable_hash(value: &str) -> u64 {
    value.bytes().fold(0xcbf29ce484222325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    })
}

fn tool_name(tool: &Value) -> Result<&str, TranslateError> {
    tool.get("name")
        .or_else(|| tool.get("function").and_then(|f| f.get("name")))
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or(TranslateError::InvalidRequest)
}

fn chat_function_tool(
    tool: &Value,
    name: &str,
    namespace_description: Option<&str>,
) -> Result<Value, TranslateError> {
    for field in ["defer_loading", "async", "allowed_callers", "output_schema"] {
        if tool.get(field).is_some_and(|value| !value.is_null()) {
            return Err(TranslateError::UnsupportedCapability);
        }
    }
    if tool.get("function").is_some() {
        return Ok(tool.clone());
    }
    let description = match (
        namespace_description,
        tool.get("description").and_then(Value::as_str),
    ) {
        (Some(namespace), Some(description)) if !namespace.is_empty() => Value::String(format!(
            "{namespace}

{description}"
        )),
        (Some(namespace), None) if !namespace.is_empty() => Value::String(namespace.to_owned()),
        (_, description) => description
            .map(|value| Value::String(value.to_owned()))
            .unwrap_or(Value::Null),
    };
    let mut function = json!({
        "name":name,
        "description":description,
        "parameters":tool.get("parameters").cloned().unwrap_or_else(|| json!({})),
    });
    if let Some(strict) = tool.get("strict") {
        function["strict"] = strict.clone();
    }
    Ok(json!({"type":"function","function":function}))
}

fn responses_call_name(
    item: &Value,
    namespace_tools: &NamespaceToolMap,
) -> Result<String, TranslateError> {
    let name = item
        .get("name")
        .and_then(Value::as_str)
        .ok_or(TranslateError::InvalidRequest)?;
    let Some(namespace) = item.get("namespace").and_then(Value::as_str) else {
        return Ok(name.to_owned());
    };
    namespace_tools
        .flattened(namespace, name)
        .map(str::to_owned)
        .ok_or(TranslateError::UnsupportedCapability)
}

fn responses_tool_choice(
    choice: &Value,
    namespace_tools: &NamespaceToolMap,
) -> Result<Value, TranslateError> {
    if choice.is_string() {
        return Ok(choice.clone());
    }
    if choice.get("type").and_then(Value::as_str) == Some("function") {
        let name = responses_call_name(choice, namespace_tools)?;
        return Ok(json!({"type":"function","function":{"name":name}}));
    }
    Err(TranslateError::UnsupportedCapability)
}
