//! Request-side conversion into provider-native Chat Completions.

use ocp_pipeline_core::ProtocolFamily;
use serde_json::{Map, Value, json};

use crate::TranslateError;

/// Converts one downstream request body into a Chat Completions request.
///
/// Chat Completions input is already native and returns byte-identical. The
/// other families parse and reserialize by design; malformed input and
/// required-but-unmappable semantics reject before any upstream call.
pub fn request_to_chat_completions(
    protocol: ProtocolFamily,
    body: &[u8],
) -> Result<Vec<u8>, TranslateError> {
    if protocol == ProtocolFamily::OpenAiChatCompletions {
        return Ok(body.to_vec());
    }
    let value: Value = serde_json::from_slice(body).map_err(|_| TranslateError::InvalidRequest)?;
    let object = value.as_object().ok_or(TranslateError::InvalidRequest)?;
    let translated = match protocol {
        ProtocolFamily::OpenAiChatCompletions => unreachable!(),
        ProtocolFamily::OpenAiResponses => crate::request_responses::responses_to_chat(object)?,
        ProtocolFamily::AnthropicMessages => crate::request_anthropic::anthropic_to_chat(object)?,
    };
    serde_json::to_vec(&translated).map_err(|_| TranslateError::InvalidRequest)
}

pub(crate) fn copy_string_field(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
    field: &str,
) -> Result<(), TranslateError> {
    let value = input
        .get(field)
        .and_then(Value::as_str)
        .ok_or(TranslateError::InvalidRequest)?;
    out.insert(field.to_owned(), Value::String(value.to_owned()));
    Ok(())
}

pub(crate) fn copy_anthropic_stop_sequences(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<(), TranslateError> {
    let Some(value) = input.get("stop_sequences") else {
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let valid = value
        .as_array()
        .is_some_and(|sequences| sequences.iter().all(Value::is_string));
    if !valid {
        return Err(TranslateError::InvalidRequest);
    }
    out.insert("stop".to_owned(), value.clone());
    Ok(())
}

pub(crate) fn copy_openai_stop(
    input: &Map<String, Value>,
    out: &mut Map<String, Value>,
) -> Result<(), TranslateError> {
    let Some(value) = input.get("stop") else {
        return Ok(());
    };
    if value.is_null() {
        return Ok(());
    }
    let valid = value.is_string()
        || value
            .as_array()
            .is_some_and(|sequences| sequences.iter().all(Value::is_string));
    if !valid {
        return Err(TranslateError::InvalidRequest);
    }
    out.insert("stop".to_owned(), value.clone());
    Ok(())
}

pub(crate) fn string_or_json(value: &Value) -> String {
    value
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| value.to_string())
}

pub(crate) fn insert_stream_usage(out: &mut Map<String, Value>) {
    if out.get("stream") != Some(&Value::Bool(true)) {
        return;
    }
    let entry = out
        .entry("stream_options".to_owned())
        .or_insert_with(|| json!({}));
    if let Some(options) = entry.as_object_mut() {
        // Translation owns the downstream terminal usage event, so this is
        // not a pass-through preference: a downstream `false` is overridden.
        options.insert("include_usage".to_owned(), Value::Bool(true));
    }
}
