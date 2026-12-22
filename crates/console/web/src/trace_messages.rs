//! Pure reassembly of captured trace bodies into conversation blocks.
//!
//! Server-side half of the Messages preview mode for the full-screen trace
//! dialog: [`request_blocks`] turns a request body and [`response_fold`]
//! turns a (possibly streamed) response body into ordered [`TraceBlock`]s.
//! Rendering decisions (collapsed thinking, tool-argument `<details>`) live
//! in the caller; this module only produces data. Malformed input yields
//! `None` instead of panicking so callers can fall back to the raw view.

mod anthropic;
mod chat;
mod json;
mod responses;
mod sse;
mod stream_anthropic;
mod stream_chat;
mod stream_responses;

use ocp_pipeline_core::ProtocolFamily;
use serde_json::Value;

use anthropic::{anthropic_request, anthropic_tools, json_anthropic_response};
use chat::{chat_request, chat_tools, json_chat_response};
use json::{array_items, json_error_message, pretty_value};
use responses::{json_responses_response, responses_request, responses_tools};
use sse::parse_sse_events;
use stream_anthropic::fold_anthropic_sse;
use stream_chat::fold_chat_sse;
use stream_responses::fold_responses_sse;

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

fn json_response(protocol: ProtocolFamily, value: &Value) -> Option<ResponseFold> {
    match protocol {
        ProtocolFamily::AnthropicMessages => json_anthropic_response(value),
        ProtocolFamily::OpenAiChatCompletions => json_chat_response(value),
        ProtocolFamily::OpenAiResponses => json_responses_response(value),
    }
}

#[cfg(test)]
mod tests;
