//! Pure reassembly of captured trace bodies into conversation blocks.
//!
//! Server-side half of the Messages preview mode for the full-screen trace
//! dialog: [`request_blocks`] turns a request body and [`response_fold`]
//! turns a (possibly streamed) response body into ordered [`TraceBlock`]s.
//! Rendering decisions (collapsed thinking, tool-argument `<details>`) live
//! in the caller; this module only produces data. Malformed input yields
//! `None` instead of panicking so callers can fall back to the raw view.

use ocp_pipeline_core::ProtocolFamily;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TraceRole {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BlockKind {
    Text,
    ToolCall,
    ToolResult,
    Thinking,
    Placeholder,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TraceBlock {
    pub kind: BlockKind,
    pub role: TraceRole,
    pub text: String,
    pub name: Option<String>,
    pub id: Option<String>,
    pub arguments: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ResponseUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub stop_reason: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct ResponseFold {
    pub blocks: Vec<TraceBlock>,
    pub usage: ResponseUsage,
    pub event_count: usize,
    pub error: Option<String>,
}

pub(crate) fn request_blocks(protocol: ProtocolFamily, raw: &str) -> Option<Vec<TraceBlock>> {
    let value: Value = serde_json::from_str(raw.trim()).ok()?;
    match protocol {
        ProtocolFamily::AnthropicMessages => anthropic_request(&value),
        ProtocolFamily::OpenAiChatCompletions => chat_request(&value),
        ProtocolFamily::OpenAiResponses => responses_request(&value),
    }
}

pub(crate) fn response_fold(protocol: ProtocolFamily, raw: &str) -> Option<ResponseFold> {
    if let Ok(value) = serde_json::from_str::<Value>(raw.trim()) {
        if let Some(error) = json_error_message(&value) {
            return Some(ResponseFold {
                error: Some(error),
                ..Default::default()
            });
        }
        if let Some(fold) = json_response(protocol, &value) {
            return Some(fold);
        }
    }
    let events = parse_sse_events(raw);
    if events.is_empty() {
        return None;
    }
    Some(match protocol {
        ProtocolFamily::AnthropicMessages => fold_anthropic_sse(&events),
        ProtocolFamily::OpenAiChatCompletions => fold_chat_sse(&events),
        ProtocolFamily::OpenAiResponses => fold_responses_sse(&events),
    })
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct TraceToolDef {
    pub name: String,
    pub description: Option<String>,
    pub schema: Option<String>, // pretty JSON of the input schema / parameters
}

/// Tool definitions declared by the request, in declaration order.
/// Empty vec when the body is unparseable or declares no tools.
pub(crate) fn request_tools(protocol: ProtocolFamily, raw: &str) -> Vec<TraceToolDef> {
    let Ok(value) = serde_json::from_str::<Value>(raw.trim()) else {
        return Vec::new();
    };
    let Some(tools) = array_items(&value, "tools") else {
        return Vec::new();
    };
    match protocol {
        ProtocolFamily::AnthropicMessages => anthropic_tools(tools),
        ProtocolFamily::OpenAiChatCompletions => chat_tools(tools),
        ProtocolFamily::OpenAiResponses => responses_tools(tools),
    }
}

fn tool_def(name: String, description: Option<&str>, schema: Option<&Value>) -> TraceToolDef {
    TraceToolDef {
        name,
        description: description.map(str::to_owned),
        schema: schema.filter(|v| !v.is_null()).map(pretty_value),
    }
}

fn anthropic_tools(items: &[Value]) -> Vec<TraceToolDef> {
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

fn chat_tools(items: &[Value]) -> Vec<TraceToolDef> {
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

fn responses_tools(items: &[Value]) -> Vec<TraceToolDef> {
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

fn text_block(role: TraceRole, text: String) -> TraceBlock {
    TraceBlock {
        kind: BlockKind::Text,
        role,
        text,
        name: None,
        id: None,
        arguments: None,
    }
}

fn thinking_block(role: TraceRole, text: String) -> TraceBlock {
    TraceBlock {
        kind: BlockKind::Thinking,
        role,
        text,
        name: None,
        id: None,
        arguments: None,
    }
}

fn placeholder(role: TraceRole, label: &str) -> TraceBlock {
    TraceBlock {
        kind: BlockKind::Placeholder,
        role,
        text: label.to_owned(),
        name: None,
        id: None,
        arguments: None,
    }
}

fn tool_call_block(
    role: TraceRole,
    name: Option<String>,
    id: Option<String>,
    arguments: Option<String>,
) -> TraceBlock {
    TraceBlock {
        kind: BlockKind::ToolCall,
        role,
        text: String::new(),
        name,
        id,
        arguments,
    }
}

fn tool_result_block(id: Option<String>, text: String) -> TraceBlock {
    TraceBlock {
        kind: BlockKind::ToolResult,
        role: TraceRole::Tool,
        text,
        name: None,
        id,
        arguments: None,
    }
}

fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn nested_u64(value: &Value, first: &str, second: &str) -> Option<u64> {
    value
        .get(first)
        .and_then(|v| v.get(second))
        .and_then(Value::as_u64)
}

/// Pretty-prints a JSON string when it parses, otherwise returns it verbatim.
fn pretty_json_str(raw: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| raw.to_owned()),
        Err(_) => raw.to_owned(),
    }
}

/// Pretty-prints a JSON value; a string value is parsed first so stringified
/// arguments become pretty JSON when possible, otherwise kept verbatim.
fn pretty_value(value: &Value) -> String {
    match value {
        Value::String(s) => pretty_json_str(s),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

/// Turns a captured `input`/`arguments` value into an arguments string.
fn arguments_from(value: Option<&Value>) -> Option<String> {
    let value = value.filter(|v| !v.is_null())?;
    Some(pretty_value(value))
}

fn join_texts(parts: Vec<&str>) -> String {
    parts.concat()
}

fn array_items<'a>(value: &'a Value, key: &str) -> Option<&'a [Value]> {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice)
}

fn json_error_message(value: &Value) -> Option<String> {
    let error = value.get("error")?;
    if error.is_null() {
        return None;
    }
    Some(
        str_field(error, "message")
            .map(str::to_owned)
            .or_else(|| error.as_str().map(str::to_owned))
            .unwrap_or_else(|| error.to_string()),
    )
}

// ---------- request: Anthropic ----------

fn anthropic_request(value: &Value) -> Option<Vec<TraceBlock>> {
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

fn chat_request(value: &Value) -> Option<Vec<TraceBlock>> {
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

fn responses_request(value: &Value) -> Option<Vec<TraceBlock>> {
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

fn json_response(protocol: ProtocolFamily, value: &Value) -> Option<ResponseFold> {
    match protocol {
        ProtocolFamily::AnthropicMessages => json_anthropic_response(value),
        ProtocolFamily::OpenAiChatCompletions => json_chat_response(value),
        ProtocolFamily::OpenAiResponses => json_responses_response(value),
    }
}

fn json_anthropic_response(value: &Value) -> Option<ResponseFold> {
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

fn json_chat_response(value: &Value) -> Option<ResponseFold> {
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

fn json_responses_response(value: &Value) -> Option<ResponseFold> {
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

struct SseEvent {
    name: Option<String>,
    data: Value,
}

fn flush_sse_event(
    events: &mut Vec<SseEvent>,
    name: &mut Option<String>,
    data_lines: &mut Vec<String>,
) {
    if data_lines.is_empty() {
        *name = None;
        return;
    }
    let payload = data_lines.join("\n");
    *data_lines = Vec::new();
    if payload == "[DONE]" {
        *name = None;
        return;
    }
    if let Ok(value) = serde_json::from_str::<Value>(&payload) {
        events.push(SseEvent {
            name: name.take(),
            data: value,
        });
    } else {
        *name = None;
    }
}

fn parse_sse_events(raw: &str) -> Vec<SseEvent> {
    let mut events = Vec::new();
    let mut name: Option<String> = None;
    let mut data_lines: Vec<String> = Vec::new();
    for line in raw.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.is_empty() {
            flush_sse_event(&mut events, &mut name, &mut data_lines);
            continue;
        }
        if let Some(rest) = line.strip_prefix("event:") {
            name = Some(rest.trim().to_owned());
        } else if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.trim_start().to_owned());
        }
    }
    flush_sse_event(&mut events, &mut name, &mut data_lines);
    events
}

fn event_name(event: &SseEvent) -> Option<&str> {
    event
        .name
        .as_deref()
        .or_else(|| str_field(&event.data, "type"))
}

fn error_from_event(event: &SseEvent) -> Option<String> {
    let data = &event.data;
    if let Some(message) = str_field(data, "message") {
        return Some(message.to_owned());
    }
    if let Some(error) = data.get("error") {
        return str_field(error, "message")
            .map(str::to_owned)
            .or_else(|| error.as_str().map(str::to_owned));
    }
    None
}

// ---------- SSE folding: Anthropic ----------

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

fn fold_anthropic_sse(events: &[SseEvent]) -> ResponseFold {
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

fn fold_chat_sse(events: &[SseEvent]) -> ResponseFold {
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

fn fold_responses_sse(events: &[SseEvent]) -> ResponseFold {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_request_reassembles_system_messages_and_tools() {
        let raw = r#"{
            "system": "You are helpful.",
            "messages": [
                {"role": "user", "content": "Hi"},
                {"role": "assistant", "content": [
                    {"type": "text", "text": "Calling tool"},
                    {"type": "tool_use", "id": "toolu_1", "name": "get_weather",
                     "input": {"city": "Hanoi"}}
                ]},
                {"role": "user", "content": [
                    {"type": "tool_result", "tool_use_id": "toalu_1", "content": "sunny"}
                ]}
            ]
        }"#;
        let blocks =
            request_blocks(ProtocolFamily::AnthropicMessages, raw).expect("case=anthropic request");
        assert_eq!(
            blocks,
            vec![
                text_block(TraceRole::System, "You are helpful.".to_owned()),
                text_block(TraceRole::User, "Hi".to_owned()),
                text_block(TraceRole::Assistant, "Calling tool".to_owned()),
                tool_call_block(
                    TraceRole::Assistant,
                    Some("get_weather".to_owned()),
                    Some("toolu_1".to_owned()),
                    Some("{\n  \"city\": \"Hanoi\"\n}".to_owned()),
                ),
                tool_result_block(Some("toalu_1".to_owned()), "sunny".to_owned()),
            ],
            "case=anthropic request blocks"
        );
    }

    #[test]
    fn anthropic_sse_folds_tool_use_deltas_and_usage() {
        let raw = concat!(
            "event: message_start\n",
            r#"data: {"type":"message_start","message":{"usage":{"input_tokens":10}}}"#,
            "\n\nevent: content_block_start\n",
            r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"toolu_1","name":"get_weather","input":{}}}"#,
            "\n\nevent: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"city\":"}}"#,
            "\n\nevent: content_block_delta\n",
            r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"\"Hanoi\"}"}}"#,
            "\n\nevent: content_block_stop\n",
            r#"data: {"type":"content_block_stop","index":0}"#,
            "\n\nevent: message_delta\n",
            r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":5,"cache_read_input_tokens":3}}"#,
            "\n\nevent: message_stop\n",
            r#"data: {"type":"message_stop"}"#,
            "\n"
        );
        let fold =
            response_fold(ProtocolFamily::AnthropicMessages, raw).expect("case=anthropic sse");
        assert_eq!(
            fold.blocks,
            vec![tool_call_block(
                TraceRole::Assistant,
                Some("get_weather".to_owned()),
                Some("toolu_1".to_owned()),
                Some("{\n  \"city\": \"Hanoi\"\n}".to_owned()),
            )],
            "case=anthropic sse folded tool call"
        );
        assert_eq!(
            fold.usage.stop_reason.as_deref(),
            Some("tool_use"),
            "case=anthropic sse stop_reason"
        );
        assert_eq!(
            fold.usage.output_tokens,
            Some(5),
            "case=anthropic sse output tokens"
        );
        assert_eq!(
            fold.usage.cache_read_tokens,
            Some(3),
            "case=anthropic sse cache read"
        );
        assert_eq!(fold.event_count, 7, "case=anthropic sse event count");
        assert_eq!(fold.error, None, "case=anthropic sse no error");
    }

    #[test]
    fn chat_sse_folds_parallel_tool_calls_by_index() {
        let raw = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"a\",\"arguments\":\"{\\\"x\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_2\",\"function\":{\"name\":\"b\",\"arguments\":\"{\\\"y\\\":2} \"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"1}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":9,\"prompt_tokens_details\":{\"cached_tokens\":2}}}\n\n",
            "data: [DONE]\n"
        );
        let fold =
            response_fold(ProtocolFamily::OpenAiChatCompletions, raw).expect("case=chat sse");
        assert_eq!(
            fold.blocks,
            vec![
                tool_call_block(
                    TraceRole::Assistant,
                    Some("a".to_owned()),
                    Some("call_1".to_owned()),
                    Some("{\n  \"x\": 1\n}".to_owned()),
                ),
                tool_call_block(
                    TraceRole::Assistant,
                    Some("b".to_owned()),
                    Some("call_2".to_owned()),
                    Some("{\n  \"y\": 2\n}".to_owned()),
                ),
            ],
            "case=chat sse parallel tool calls"
        );
        assert_eq!(
            fold.usage.stop_reason.as_deref(),
            Some("tool_calls"),
            "case=chat sse finish_reason"
        );
        assert_eq!(
            fold.usage.input_tokens,
            Some(7),
            "case=chat sse prompt tokens"
        );
        assert_eq!(
            fold.usage.cache_read_tokens,
            Some(2),
            "case=chat sse cached tokens"
        );
        assert_eq!(
            fold.event_count, 4,
            "case=chat sse event count excludes [DONE]"
        );
    }

    #[test]
    fn responses_sse_folds_text_and_function_call_arguments() {
        let raw = concat!(
            "event: response.output_item.added\n",
            r#"data: {"type":"response.output_item.added","output_index":0,"item":{"type":"message"}}"#,
            "\n\nevent: response.output_text.delta\n",
            r#"data: {"type":"response.output_text.delta","output_index":0,"delta":"Hello "}"#,
            "\n\nevent: response.output_item.added\n",
            r#"data: {"type":"response.output_item.added","output_index":1,"item":{"type":"function_call","call_id":"call_9","name":"lookup"}}"#,
            "\n\nevent: response.function_call_arguments.delta\n",
            r#"data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"{\"q\":"}"#,
            "\n\nevent: response.function_call_arguments.delta\n",
            r#"data: {"type":"response.function_call_arguments.delta","output_index":1,"delta":"\"x\"}"}"#,
            "\n\nevent: response.completed\n",
            r#"data: {"type":"response.completed","response":{"status":"completed","usage":{"input_tokens":11,"output_tokens":4,"input_tokens_details":{"cached_tokens":1}}}}"#,
            "\n"
        );
        let fold = response_fold(ProtocolFamily::OpenAiResponses, raw).expect("case=responses sse");
        assert_eq!(
            fold.blocks,
            vec![
                text_block(TraceRole::Assistant, "Hello ".to_owned()),
                tool_call_block(
                    TraceRole::Assistant,
                    Some("lookup".to_owned()),
                    Some("call_9".to_owned()),
                    Some("{\n  \"q\": \"x\"\n}".to_owned()),
                ),
            ],
            "case=responses sse blocks"
        );
        assert_eq!(
            fold.usage.input_tokens,
            Some(11),
            "case=responses sse input tokens"
        );
        assert_eq!(
            fold.usage.output_tokens,
            Some(4),
            "case=responses sse output tokens"
        );
        assert_eq!(
            fold.usage.cache_read_tokens,
            Some(1),
            "case=responses sse cached tokens"
        );
        assert_eq!(
            fold.usage.stop_reason.as_deref(),
            Some("completed"),
            "case=responses sse status"
        );
    }

    #[test]
    fn non_streaming_chat_json_response_folds_message() {
        let raw = r#"{
            "choices": [{"message": {"role": "assistant", "content": "Done"}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 3, "completion_tokens": 4, "prompt_tokens_details": {"cached_tokens": 1}}
        }"#;
        let fold =
            response_fold(ProtocolFamily::OpenAiChatCompletions, raw).expect("case=chat json");
        assert_eq!(
            fold.blocks,
            vec![text_block(TraceRole::Assistant, "Done".to_owned())],
            "case=chat json blocks"
        );
        assert_eq!(
            fold.usage.stop_reason.as_deref(),
            Some("stop"),
            "case=chat json finish_reason"
        );
        assert_eq!(
            fold.usage.input_tokens,
            Some(3),
            "case=chat json prompt tokens"
        );
        assert_eq!(
            fold.usage.output_tokens,
            Some(4),
            "case=chat json completion tokens"
        );
        assert_eq!(
            fold.usage.cache_read_tokens,
            Some(1),
            "case=chat json cached tokens"
        );
        assert_eq!(fold.event_count, 0, "case=chat json event count");
    }

    #[test]
    fn chat_sse_preserves_text_tool_text_segment_order() {
        let raw = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"lookup\",\"arguments\":\"{\\\"q\\\":\\\"x\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n"
        );
        let fold = response_fold(ProtocolFamily::OpenAiChatCompletions, raw)
            .expect("case=chat interleaved");
        assert_eq!(
            fold.blocks,
            vec![
                text_block(TraceRole::Assistant, "a".to_owned()),
                tool_call_block(
                    TraceRole::Assistant,
                    Some("lookup".to_owned()),
                    Some("call_1".to_owned()),
                    Some("{\n  \"q\": \"x\"\n}".to_owned()),
                ),
                text_block(TraceRole::Assistant, "b".to_owned()),
            ],
            "case=chat sse text/tool/text order"
        );
    }

    #[test]
    fn chat_sse_reasoning_content_precedes_content() {
        let raw = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"think \"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hard\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"Done\"}}]}\n\n",
            "data: [DONE]\n"
        );
        let fold = response_fold(ProtocolFamily::OpenAiChatCompletions, raw)
            .expect("case=chat reasoning sse");
        assert_eq!(
            fold.blocks,
            vec![
                thinking_block(TraceRole::Assistant, "think hard".to_owned()),
                text_block(TraceRole::Assistant, "Done".to_owned()),
            ],
            "case=chat sse reasoning first"
        );
    }

    #[test]
    fn chat_request_assistant_reasoning_content_is_thinking_block() {
        let raw = r#"{"messages":[
            {"role":"user","content":"Hi"},
            {"role":"assistant","reasoning_content":"pondering","content":"Hello","tool_calls":[{"id":"call_1","function":{"name":"lookup","arguments":"{}"}}]}
        ]}"#;
        let blocks = request_blocks(ProtocolFamily::OpenAiChatCompletions, raw)
            .expect("case=chat request reasoning");
        assert_eq!(
            blocks,
            vec![
                text_block(TraceRole::User, "Hi".to_owned()),
                thinking_block(TraceRole::Assistant, "pondering".to_owned()),
                text_block(TraceRole::Assistant, "Hello".to_owned()),
                tool_call_block(
                    TraceRole::Assistant,
                    Some("lookup".to_owned()),
                    Some("call_1".to_owned()),
                    Some("{}".to_owned()),
                ),
            ],
            "case=chat request reasoning before content/tool"
        );
    }

    #[test]
    fn non_streaming_chat_json_reasoning_content_precedes_tool_calls() {
        let raw = r#"{
            "choices": [{"message": {"role": "assistant", "reasoning_content": "thinking", "content": null, "tool_calls": [{"id": "call_1", "function": {"name": "lookup", "arguments": "{}"}}]}, "finish_reason": "tool_calls"}]
        }"#;
        let fold = response_fold(ProtocolFamily::OpenAiChatCompletions, raw)
            .expect("case=chat json reasoning");
        assert_eq!(
            fold.blocks,
            vec![
                thinking_block(TraceRole::Assistant, "thinking".to_owned()),
                tool_call_block(
                    TraceRole::Assistant,
                    Some("lookup".to_owned()),
                    Some("call_1".to_owned()),
                    Some("{}".to_owned()),
                ),
            ],
            "case=chat json reasoning then tool call"
        );
    }

    #[test]
    fn error_payload_folds_to_error_with_empty_blocks() {
        let fold = response_fold(
            ProtocolFamily::AnthropicMessages,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"bad model"}}"#,
        )
        .expect("case=error payload");
        assert_eq!(
            fold.error.as_deref(),
            Some("bad model"),
            "case=error payload message"
        );
        assert!(fold.blocks.is_empty(), "case=error payload blocks empty");
        assert_eq!(fold.event_count, 0, "case=error payload event count");
    }

    #[test]
    fn garbage_returns_none_for_both_functions() {
        for protocol in [
            ProtocolFamily::AnthropicMessages,
            ProtocolFamily::OpenAiChatCompletions,
            ProtocolFamily::OpenAiResponses,
        ] {
            assert_eq!(
                request_blocks(protocol, "not json at all"),
                None,
                "case=request garbage {protocol:?}"
            );
            assert_eq!(
                response_fold(protocol, "not json at all"),
                None,
                "case=response garbage {protocol:?}"
            );
            assert_eq!(
                request_blocks(protocol, ""),
                None,
                "case=request empty {protocol:?}"
            );
            assert_eq!(
                response_fold(protocol, ""),
                None,
                "case=response empty {protocol:?}"
            );
        }
        assert_eq!(
            request_blocks(ProtocolFamily::AnthropicMessages, r#"{"model":"x"}"#),
            None,
            "case=request without system or messages"
        );
    }

    #[test]
    fn request_tools_extracts_all_three_protocols() {
        let anthropic = request_tools(
            ProtocolFamily::AnthropicMessages,
            r#"{"tools":[
                {"name":"Read","description":"Read a file","input_schema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}},
                {"description":"unnamed","input_schema":{}}
            ]}"#,
        );
        assert_eq!(
            anthropic,
            vec![TraceToolDef {
                name: "Read".to_owned(),
                description: Some("Read a file".to_owned()),
                schema: Some(
                    "{\n  \"properties\": {\n    \"path\": {\n      \"type\": \"string\"\n    }\n  },\n  \"required\": [\n    \"path\"\n  ],\n  \"type\": \"object\"\n}"
                        .to_owned(),
                ),
            }],
            "case=anthropic tools"
        );

        let chat = request_tools(
            ProtocolFamily::OpenAiChatCompletions,
            r#"{"tools":[
                {"type":"function","function":{"name":"search","description":"Search the web","parameters":{"type":"object","properties":{"q":{"type":"string"}}}}},
                {"type":"function","function":{"description":"unnamed"}}
            ]}"#,
        );
        assert_eq!(
            chat,
            vec![TraceToolDef {
                name: "search".to_owned(),
                description: Some("Search the web".to_owned()),
                schema: Some(
                    "{\n  \"properties\": {\n    \"q\": {\n      \"type\": \"string\"\n    }\n  },\n  \"type\": \"object\"\n}"
                        .to_owned(),
                ),
            }],
            "case=chat tools"
        );

        let responses = request_tools(
            ProtocolFamily::OpenAiResponses,
            r#"{"tools":[
                {"type":"function","name":"lookup","description":"Look it up","parameters":{"type":"object"}},
                {"type":"web_search","name":"web"},
                {"name":"typeless","parameters":{"type":"object"}}
            ]}"#,
        );
        assert_eq!(
            responses,
            vec![
                TraceToolDef {
                    name: "lookup".to_owned(),
                    description: Some("Look it up".to_owned()),
                    schema: Some("{\n  \"type\": \"object\"\n}".to_owned()),
                },
                TraceToolDef {
                    name: "typeless".to_owned(),
                    description: None,
                    schema: Some("{\n  \"type\": \"object\"\n}".to_owned()),
                },
            ],
            "case=responses tools"
        );

        for protocol in [
            ProtocolFamily::AnthropicMessages,
            ProtocolFamily::OpenAiChatCompletions,
            ProtocolFamily::OpenAiResponses,
        ] {
            assert!(
                request_tools(protocol, "not json at all").is_empty(),
                "case=tools garbage {protocol:?}"
            );
            assert!(
                request_tools(protocol, r#"{"model":"x"}"#).is_empty(),
                "case=tools no tools key {protocol:?}"
            );
        }
    }
}
