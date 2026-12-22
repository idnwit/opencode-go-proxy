//! JSON field accessors shared by the protocol folds.

use serde_json::Value;

pub(super) fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub(super) fn u64_field(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

pub(super) fn nested_u64(value: &Value, first: &str, second: &str) -> Option<u64> {
    value
        .get(first)
        .and_then(|v| v.get(second))
        .and_then(Value::as_u64)
}

/// Pretty-prints a JSON string when it parses, otherwise returns it verbatim.
pub(super) fn pretty_json_str(raw: &str) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| raw.to_owned()),
        Err(_) => raw.to_owned(),
    }
}

/// Pretty-prints a JSON value; a string value is parsed first so stringified
/// arguments become pretty JSON when possible, otherwise kept verbatim.
pub(super) fn pretty_value(value: &Value) -> String {
    match value {
        Value::String(s) => pretty_json_str(s),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

/// Turns a captured `input`/`arguments` value into an arguments string.
pub(super) fn arguments_from(value: Option<&Value>) -> Option<String> {
    let value = value.filter(|v| !v.is_null())?;
    Some(pretty_value(value))
}

pub(super) fn join_texts(parts: Vec<&str>) -> String {
    parts.concat()
}

pub(super) fn array_items<'a>(value: &'a Value, key: &str) -> Option<&'a [Value]> {
    value.get(key).and_then(Value::as_array).map(Vec::as_slice)
}

pub(super) fn json_error_message(value: &Value) -> Option<String> {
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
