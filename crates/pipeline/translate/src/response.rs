//! Non-streaming Chat Completions → downstream protocol conversion. The same
//! value builders back the streaming terminal events so the two modes cannot
//! diverge semantically.

use ocp_pipeline_core::ProtocolFamily;
use serde_json::{Map, Value, json};

use crate::TranslateError;
use crate::stream::ResponsesResponseContext;

/// Converts one complete non-streaming Chat Completions body.
pub fn chat_response_to_protocol(
    protocol: ProtocolFamily,
    body: &[u8],
) -> Result<Vec<u8>, TranslateError> {
    chat_response_to_protocol_with_context(protocol, body, None)
}

pub(crate) fn chat_response_to_protocol_with_context(
    protocol: ProtocolFamily,
    body: &[u8],
    responses_context: Option<&ResponsesResponseContext>,
) -> Result<Vec<u8>, TranslateError> {
    if protocol == ProtocolFamily::OpenAiChatCompletions {
        return Ok(body.to_vec());
    }
    let chat: Value =
        serde_json::from_slice(body).map_err(|_| TranslateError::MalformedUpstream)?;
    let converted = match protocol {
        ProtocolFamily::OpenAiChatCompletions => unreachable!(),
        ProtocolFamily::OpenAiResponses => chat_to_responses(&chat, responses_context)?,
        ProtocolFamily::AnthropicMessages => chat_to_anthropic(&chat)?,
    };
    serde_json::to_vec(&converted).map_err(|_| TranslateError::MalformedUpstream)
}

/// Converts an upstream OpenAI-style error envelope when the downstream
/// family has a different outer envelope. Unknown or malformed bodies pass
/// through unchanged: error translation is best-effort and never hides the
/// provider's original failure bytes behind a synthetic success shape.
pub fn chat_error_to_protocol(protocol: ProtocolFamily, body: &[u8]) -> Vec<u8> {
    if protocol != ProtocolFamily::AnthropicMessages {
        return body.to_vec();
    }
    let Ok(mut value) = serde_json::from_slice::<Value>(body) else {
        return body.to_vec();
    };
    if value.get("error").is_none() {
        return body.to_vec();
    }
    value["type"] = Value::String("error".to_owned());
    serde_json::to_vec(&value).unwrap_or_else(|_| body.to_vec())
}

pub(crate) fn chat_to_anthropic(chat: &Value) -> Result<Value, TranslateError> {
    let choice = first_choice(chat)?;
    let message = choice
        .get("message")
        .ok_or(TranslateError::MalformedUpstream)?;
    let mut content = Vec::new();
    if let Some(reasoning) = reasoning_text(message) {
        content.push(json!({"type":"thinking","thinking":reasoning,"signature":""}));
    }
    let text = message_text(message);
    if !text.is_empty() {
        content.push(json!({"type":"text","text":text}));
    }
    for call in message
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let arguments = call
            .get("function")
            .and_then(|f| f.get("arguments"))
            .and_then(Value::as_str)
            .unwrap_or("{}");
        let input: Value =
            serde_json::from_str(arguments).map_err(|_| TranslateError::MalformedUpstream)?;
        content.push(json!({
            "type":"tool_use",
            "id":call.get("id").cloned().unwrap_or(Value::Null),
            "name":call.get("function").and_then(|f| f.get("name")).cloned().unwrap_or(Value::Null),
            "input":input,
        }));
    }
    let finish = choice.get("finish_reason").and_then(Value::as_str);
    Ok(json!({
        "id":chat.get("id").cloned().unwrap_or_else(|| json!("msg_translated")),
        "type":"message",
        "role":"assistant",
        "model":chat.get("model").cloned().unwrap_or(Value::Null),
        "content":content,
        "stop_reason":anthropic_stop_reason(finish),
        "stop_sequence":null,
        "usage":anthropic_usage(chat.get("usage")),
    }))
}

pub(crate) fn chat_to_responses(
    chat: &Value,
    responses_context: Option<&ResponsesResponseContext>,
) -> Result<Value, TranslateError> {
    let choice = first_choice(chat)?;
    let message = choice
        .get("message")
        .ok_or(TranslateError::MalformedUpstream)?;
    let mut output = Vec::new();
    let default_context;
    let context = match responses_context {
        Some(context) => context,
        None => {
            default_context = ResponsesResponseContext::default();
            &default_context
        }
    };
    if let Some(reasoning) = reasoning_text(message) {
        output.push(json!({
            "id":"rs_1",
            "type":"reasoning",
            "status":"completed",
            "summary":[{"type":"summary_text","text":reasoning}],
        }));
    }
    let text = message_text(message);
    if !text.is_empty() {
        output.push(json!({
            "id":"item_1",
            "type":"message",
            "status":"completed",
            "role":"assistant",
            "content":[{"type":"output_text","text":text,"annotations":[]}],
        }));
    }
    for (index, call) in message
        .get("tool_calls")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
    {
        output.push(function_call_item(
            index + 1,
            call,
            &tool_arguments(call),
            context,
        ));
    }
    let finish = choice.get("finish_reason").and_then(Value::as_str);
    let incomplete = finish == Some("length");
    let mut response = Map::new();
    response.insert(
        "id".to_owned(),
        chat.get("id")
            .cloned()
            .unwrap_or_else(|| json!("resp_translated")),
    );
    response.insert("object".to_owned(), Value::String("response".to_owned()));
    response.insert(
        "created_at".to_owned(),
        chat.get("created").cloned().unwrap_or(Value::Null),
    );
    response.insert(
        "model".to_owned(),
        chat.get("model").cloned().unwrap_or(Value::Null),
    );
    response.insert(
        "status".to_owned(),
        Value::String(
            if incomplete {
                "incomplete"
            } else {
                "completed"
            }
            .to_owned(),
        ),
    );
    if incomplete {
        response.insert(
            "incomplete_details".to_owned(),
            json!({"reason":"max_output_tokens"}),
        );
    }
    response.insert("output".to_owned(), Value::Array(output));
    response.insert(
        "parallel_tool_calls".to_owned(),
        context.parallel_tool_calls.clone(),
    );
    response.insert("tool_choice".to_owned(), context.tool_choice.clone());
    response.insert("tools".to_owned(), context.tools.clone());
    if !text.is_empty() {
        response.insert("output_text".to_owned(), Value::String(text));
    }
    if let Some(usage) = chat.get("usage") {
        response.insert("usage".to_owned(), responses_usage(usage));
    }
    Ok(Value::Object(response))
}

fn first_choice(chat: &Value) -> Result<&Value, TranslateError> {
    chat.get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .ok_or(TranslateError::MalformedUpstream)
}

pub(crate) fn message_text(message: &Value) -> String {
    match message.get("content") {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

pub(crate) fn reasoning_text(message: &Value) -> Option<&str> {
    message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

pub(crate) fn anthropic_stop_reason(finish: Option<&str>) -> &'static str {
    match finish {
        Some("length") => "max_tokens",
        Some("tool_calls") => "tool_use",
        _ => "end_turn",
    }
}

pub(crate) fn responses_stop_status(finish: Option<&str>) -> &'static str {
    match finish {
        Some("length") => "incomplete",
        _ => "completed",
    }
}

pub(crate) fn anthropic_usage(usage: Option<&Value>) -> Value {
    let Some(usage) = usage else {
        return json!({});
    };
    let cached = cached_tokens(usage).unwrap_or(0);
    let mut out = Map::new();
    if let Some(prompt) = usage.get("prompt_tokens").and_then(Value::as_u64) {
        out.insert(
            "input_tokens".to_owned(),
            Value::Number(prompt.saturating_sub(cached).into()),
        );
    }
    if let Some(output) = usage.get("completion_tokens").and_then(Value::as_u64) {
        out.insert("output_tokens".to_owned(), Value::Number(output.into()));
    }
    if let Some(cached) = cached_tokens(usage) {
        out.insert(
            "cache_read_input_tokens".to_owned(),
            Value::Number(cached.into()),
        );
    }
    Value::Object(out)
}

pub(crate) fn responses_usage(usage: &Value) -> Value {
    let mut out = Map::new();
    for (from, to) in [
        ("prompt_tokens", "input_tokens"),
        ("completion_tokens", "output_tokens"),
        ("total_tokens", "total_tokens"),
    ] {
        if let Some(value) = usage.get(from) {
            out.insert(to.to_owned(), value.clone());
        }
    }
    // Strict Responses clients require detail objects and their numeric
    // fields. Chat Completions omits absent details, so zero is the explicit
    // compatibility value while observed cache/reasoning counts stay exact.
    out.insert(
        "input_tokens_details".to_owned(),
        json!({
            "cache_write_tokens":0,
            "cached_tokens":cached_tokens(usage).unwrap_or(0),
        }),
    );
    out.insert(
        "output_tokens_details".to_owned(),
        json!({
            "reasoning_tokens":usage
                .get("completion_tokens_details")
                .and_then(|v| v.get("reasoning_tokens"))
                .cloned()
                .unwrap_or_else(|| Value::Number(0.into())),
        }),
    );
    Value::Object(out)
}

pub(crate) fn cached_tokens(usage: &Value) -> Option<u64> {
    usage
        .get("prompt_tokens_details")
        .and_then(|v| v.get("cached_tokens"))
        .and_then(Value::as_u64)
}

pub(crate) fn tool_arguments(call: &Value) -> String {
    call.get("function")
        .and_then(|f| f.get("arguments"))
        .and_then(Value::as_str)
        .unwrap_or("{}")
        .to_owned()
}

pub(crate) fn function_call_item(
    index: usize,
    call: &Value,
    arguments: &str,
    context: &ResponsesResponseContext,
) -> Value {
    let flat_name = call
        .get("function")
        .and_then(|f| f.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let (name, namespace) = context.namespace_tools.split_flattened(flat_name);
    let mut item = json!({
        "id":format!("fc_{index}"),
        "type":"function_call",
        "status":"completed",
        "call_id":call.get("id").cloned().unwrap_or(Value::Null),
        "name":name,
        "arguments":arguments,
    });
    if let Some(namespace) = namespace {
        item["namespace"] = Value::String(namespace);
    }
    item
}
