//! Tolerant SSE event splitting for captured response bodies.

use serde_json::Value;

use super::json::str_field;

pub(super) struct SseEvent {
    pub(super) name: Option<String>,
    pub(super) data: Value,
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

pub(super) fn parse_sse_events(raw: &str) -> Vec<SseEvent> {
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

pub(super) fn event_name(event: &SseEvent) -> Option<&str> {
    event
        .name
        .as_deref()
        .or_else(|| str_field(&event.data, "type"))
}

pub(super) fn error_from_event(event: &SseEvent) -> Option<String> {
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
