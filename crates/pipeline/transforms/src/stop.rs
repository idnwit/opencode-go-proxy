//! Stop-sequence emulation for Anthropic Messages responses.
//!
//! Implements `docs/specs/core/10-model-aliases.md` §Stop-sequence emulation:
//! the upstream route cannot apply the client's stop sequences, so this
//! transform ends the visible text at the first match and reports the stop.
//! Frames it does not need to change forward byte-identical.

use std::collections::BTreeMap;

use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, SseEvent, Transform, TransformContext,
};
use serde_json::{Value, json};

/// Applies stop sequences to one Anthropic Messages response.
///
/// Streams arrive as [`Frame::ServerSentEvent`] frames; a non-streaming
/// response arrives as one [`Frame::BodyChunk`] holding the complete document.
pub struct StopSequenceEmulation {
    stops: Vec<String>,
    /// Blocks open downstream, each with its held text: a tail that may still
    /// begin a stop sequence. Non-text blocks hold nothing.
    open: BTreeMap<u64, String>,
    /// The sequence that ended the visible output.
    matched: Option<String>,
}

/// Result of scanning one text for the first completed stop sequence.
enum Scan {
    /// Text before the match, and the matched sequence.
    Matched(String, String),
    /// Text safe to release, and the tail that may still begin a match.
    Clear(String, String),
}

impl StopSequenceEmulation {
    /// Creates the emulation for one response. Empty sequences are ignored.
    pub fn new(stops: Vec<String>) -> Self {
        Self {
            stops: stops.into_iter().filter(|stop| !stop.is_empty()).collect(),
            open: BTreeMap::new(),
            matched: None,
        }
    }

    /// Finds the match that completes first; ties go to the longest sequence.
    fn scan(&self, text: String) -> Scan {
        let first = self
            .stops
            .iter()
            .filter_map(|stop| {
                text.find(stop)
                    .map(|start| (start + stop.len(), start, stop))
            })
            .min();
        if let Some((_, start, stop)) = first {
            return Scan::Matched(text[..start].to_owned(), stop.clone());
        }
        let held = text
            .char_indices()
            .map(|(index, _)| index)
            .find(|index| {
                self.stops
                    .iter()
                    .any(|stop| stop.starts_with(&text[*index..]))
            })
            .unwrap_or(text.len());
        Scan::Clear(text[..held].to_owned(), text[held..].to_owned())
    }

    fn on_event(&mut self, event: SseEvent) -> Vec<Action> {
        let Ok(value) = serde_json::from_slice::<Value>(event.data()) else {
            return forward(event);
        };
        let index = value["index"].as_u64().unwrap_or(0);
        match value["type"].as_str() {
            Some("content_block_start") => self.on_block_start(event, value, index),
            Some("content_block_delta") => self.on_block_delta(event, &value, index),
            Some("content_block_stop") => self.on_block_stop(event, index),
            Some("message_delta") => self.on_message_delta(event, value),
            _ => forward(event),
        }
    }

    fn on_block_start(&mut self, event: SseEvent, mut value: Value, index: u64) -> Vec<Action> {
        if self.matched.is_some() {
            return vec![Action::Drop];
        }
        self.open.insert(index, String::new());
        let initial = match value["content_block"]["text"].as_str() {
            Some(text) if !text.is_empty() => text.to_owned(),
            _ => return forward(event),
        };
        // Initial text is matched like any delta, so a sequence may begin in it.
        value["content_block"]["text"] = json!("");
        let mut actions = vec![replace("content_block_start", &value)];
        actions.extend(self.on_text(None, index, &initial));
        actions
    }

    fn on_block_delta(&mut self, event: SseEvent, value: &Value, index: u64) -> Vec<Action> {
        if self.matched.is_some() {
            return vec![Action::Drop];
        }
        if value["delta"]["type"] != "text_delta" {
            return forward(event);
        }
        match value["delta"]["text"].as_str() {
            Some(text) => self.on_text(Some(event), index, text),
            None => forward(event),
        }
    }

    /// Releases the text of one delta. `event` is the original frame, reused
    /// when its text passes through whole.
    fn on_text(&mut self, event: Option<SseEvent>, index: u64, text: &str) -> Vec<Action> {
        let held = self.open.remove(&index).unwrap_or_default();
        let had_held = !held.is_empty();
        match self.scan(held + text) {
            Scan::Matched(before, stop) => {
                self.matched = Some(stop);
                let mut actions = text_delta(index, &before);
                actions.push(replace(
                    "content_block_stop",
                    &json!({"type": "content_block_stop", "index": index}),
                ));
                actions
            }
            Scan::Clear(released, tail) => {
                let unchanged = !had_held && tail.is_empty();
                self.open.insert(index, tail);
                match event {
                    Some(event) if unchanged => forward(event),
                    _ if released.is_empty() => vec![Action::Drop],
                    _ => text_delta(index, &released),
                }
            }
        }
    }

    fn on_block_stop(&mut self, event: SseEvent, index: u64) -> Vec<Action> {
        // A block absent here was closed by the match or never opened downstream.
        let Some(held) = self.open.remove(&index) else {
            return if self.matched.is_some() {
                vec![Action::Drop]
            } else {
                forward(event)
            };
        };
        let mut actions = text_delta(index, &held);
        actions.push(Action::Forward(Frame::ServerSentEvent(event)));
        actions
    }

    fn on_message_delta(&self, event: SseEvent, mut value: Value) -> Vec<Action> {
        let Some(stop) = &self.matched else {
            return forward(event);
        };
        if !value["delta"].is_object() {
            return forward(event);
        }
        value["delta"]["stop_reason"] = json!("stop_sequence");
        value["delta"]["stop_sequence"] = json!(stop);
        vec![replace("message_delta", &value)]
    }

    /// Truncates one complete non-streaming message at the first match.
    fn on_document(&self, chunk: BodyChunk) -> Vec<Action> {
        let unchanged = |chunk| vec![Action::Forward(Frame::BodyChunk(chunk))];
        let Ok(mut value) = serde_json::from_slice::<Value>(chunk.as_bytes()) else {
            return unchanged(chunk);
        };
        let Some(content) = value.get_mut("content").and_then(Value::as_array_mut) else {
            return unchanged(chunk);
        };
        let hit = content.iter().enumerate().find_map(|(position, block)| {
            if block["type"] != "text" {
                return None;
            }
            match self.scan(block["text"].as_str()?.to_owned()) {
                Scan::Matched(before, stop) => Some((position, before, stop)),
                Scan::Clear(..) => None,
            }
        });
        let Some((position, before, stop)) = hit else {
            return unchanged(chunk);
        };
        content.truncate(position + 1);
        content[position]["text"] = json!(before);
        value["stop_reason"] = json!("stop_sequence");
        value["stop_sequence"] = json!(stop);
        vec![Action::Replace(Frame::BodyChunk(BodyChunk::from_bytes(
            value.to_string().into_bytes(),
        )))]
    }
}

impl Transform for StopSequenceEmulation {
    fn transform(&mut self, frame: Frame, context: &TransformContext) -> Vec<Action> {
        if context.direction() != Direction::UpstreamToDownstream {
            return vec![Action::Forward(frame)];
        }
        match frame {
            Frame::ServerSentEvent(event) => self.on_event(event),
            Frame::BodyChunk(chunk) => self.on_document(chunk),
            headers @ Frame::Headers(_) => vec![Action::Forward(headers)],
        }
    }
}

fn forward(event: SseEvent) -> Vec<Action> {
    vec![Action::Forward(Frame::ServerSentEvent(event))]
}

fn replace(name: &str, value: &Value) -> Action {
    let data = value.to_string();
    let raw = format!("event: {name}\ndata: {data}\n\n").into_bytes();
    Action::Replace(Frame::ServerSentEvent(SseEvent::from_raw(
        Some(name.to_owned()),
        data.into_bytes(),
        raw,
    )))
}

/// One text delta event, or nothing for empty text.
fn text_delta(index: u64, text: &str) -> Vec<Action> {
    if text.is_empty() {
        return Vec::new();
    }
    vec![replace(
        "content_block_delta",
        &json!({
            "type": "content_block_delta",
            "index": index,
            "delta": {"type": "text_delta", "text": text},
        }),
    )]
}
