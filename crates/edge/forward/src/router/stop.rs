//! Stop-sequence emulation around one routed exchange.
//!
//! Implements `docs/specs/core/10-model-aliases.md` §Stop-sequence emulation
//! for targets whose upstream route rejects custom stop sequences: the request
//! side removes the member, the response side drives the pure
//! [`StopSequenceEmulation`] transform over the exchange bytes.

use std::ops::Range;

use ocp_edge_api::{ErrorCode, InferenceResponseHead, ProxyError};
use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, ProtocolFamily, Transform, TransformContext,
};
use ocp_pipeline_frames::{FrameDecoder, FrameDecoderMode};
use ocp_pipeline_transforms::StopSequenceEmulation;
use serde_json::Value;

use super::rewrite::{JsonTokens, ScanToken};

/// Largest non-streaming body buffered for emulation.
const MAX_EMULATED_BODY_BYTES: usize = 1024 * 1024;

const MEMBER: &str = "stop_sequences";

/// Removes the stop sequences from an Anthropic Messages body and returns
/// them, or leaves the body untouched when there is nothing to emulate.
pub(super) fn take_stop_sequences(
    protocol: ProtocolFamily,
    body: &mut Vec<u8>,
) -> Option<Vec<String>> {
    if protocol != ProtocolFamily::AnthropicMessages {
        return None;
    }
    let value: Value = serde_json::from_slice(body).ok()?;
    let stops: Vec<String> = value
        .get(MEMBER)?
        .as_array()?
        .iter()
        .map(|stop| stop.as_str().map(str::to_owned))
        .collect::<Option<_>>()?;
    if stops.iter().all(String::is_empty) {
        return None;
    }
    *body = without_member(body);
    Some(stops)
}

/// Drops every top-level `stop_sequences` member with one adjacent comma,
/// keeping all other bytes. `body` must be a valid JSON object.
fn without_member(body: &[u8]) -> Vec<u8> {
    let mut scan = MemberScan::default();
    let mut tokens = JsonTokens::new(body);
    while let Some(token) = tokens.next_token() {
        match token {
            ScanToken::Punct(byte) => scan.punct(byte, tokens.position()),
            ScanToken::String { start, end } => scan.string(&body[start..end]),
            ScanToken::Atom => {}
        }
    }
    let kept: Vec<&[u8]> = scan.kept.into_iter().map(|range| &body[range]).collect();
    [&body[..scan.open], &kept.join(&b','), &body[scan.close..]].concat()
}

/// Splits one JSON object into its top-level members.
#[derive(Default)]
struct MemberScan {
    depth: usize,
    /// Just past the opening brace.
    open: usize,
    /// At the closing brace.
    close: usize,
    member_start: usize,
    at_key: bool,
    is_target: bool,
    /// Members other than the target, without their separating commas.
    kept: Vec<Range<usize>>,
}

impl MemberScan {
    /// Observes one structural byte ending at `end`.
    fn punct(&mut self, byte: u8, end: usize) {
        match (byte, self.depth) {
            (b'{' | b'[', depth) => {
                self.depth += 1;
                if depth == 0 {
                    self.open = end;
                    self.begin_member(end);
                }
            }
            (b'}' | b']', depth) => {
                self.depth = depth.saturating_sub(1);
                if depth == 1 {
                    self.close = end - 1;
                    self.end_member(end - 1);
                }
            }
            (b',', 1) => {
                self.end_member(end - 1);
                self.begin_member(end);
            }
            _ => {}
        }
    }

    fn string(&mut self, quoted: &[u8]) {
        if std::mem::take(&mut self.at_key) {
            self.is_target =
                serde_json::from_slice::<String>(quoted).is_ok_and(|key| key == MEMBER);
        }
    }

    fn begin_member(&mut self, start: usize) {
        self.member_start = start;
        self.at_key = true;
        self.is_target = false;
    }

    fn end_member(&mut self, end: usize) {
        if !self.is_target {
            self.kept.push(self.member_start..end);
        }
    }
}

/// Response-side stage of one emulated exchange.
pub(super) struct StopStage {
    emulation: StopSequenceEmulation,
    body: Framing,
}

enum Framing {
    Stream(FrameDecoder),
    Document(Vec<u8>),
}

impl StopStage {
    /// Creates the stage for a successful response; error responses pass
    /// through, so they get none.
    pub(super) fn for_response(head: &InferenceResponseHead, stops: Vec<String>) -> Option<Self> {
        if !(200..=299).contains(&head.status()) {
            return None;
        }
        let is_sse = head.headers().iter().any(|header| {
            header.name().eq_ignore_ascii_case("content-type")
                && header
                    .value()
                    .to_ascii_lowercase()
                    .starts_with("text/event-stream")
        });
        Some(Self {
            emulation: StopSequenceEmulation::new(stops),
            body: if is_sse {
                Framing::Stream(FrameDecoder::new(FrameDecoderMode::ServerSentEvents))
            } else {
                Framing::Document(Vec::new())
            },
        })
    }

    /// Accepts upstream bytes and returns the bytes ready for downstream.
    pub(super) fn accept(&mut self, chunk: &[u8]) -> Result<Vec<u8>, ProxyError> {
        let frames = match &mut self.body {
            Framing::Stream(decoder) => decoder.accept(chunk),
            Framing::Document(buffer) => {
                if buffer.len() + chunk.len() > MAX_EMULATED_BODY_BYTES {
                    return Err(ProxyError::new(
                        ErrorCode::UpstreamUnreachableError,
                        "upstream response is too large for stop-sequence emulation",
                    ));
                }
                buffer.extend_from_slice(chunk);
                Vec::new()
            }
        };
        Ok(self.emulate(frames))
    }

    /// Ends the response and returns the remaining bytes. Later calls return
    /// nothing.
    pub(super) fn finish(&mut self) -> Vec<u8> {
        let frames = match &mut self.body {
            Framing::Stream(decoder) => decoder.finish(),
            Framing::Document(buffer) if buffer.is_empty() => Vec::new(),
            Framing::Document(buffer) => {
                vec![Frame::BodyChunk(BodyChunk::from_bytes(std::mem::take(
                    buffer,
                )))]
            }
        };
        self.emulate(frames)
    }

    fn emulate(&mut self, frames: Vec<Frame>) -> Vec<u8> {
        let context = TransformContext::new(
            Direction::UpstreamToDownstream,
            ProtocolFamily::AnthropicMessages,
            None,
        );
        let mut out = Vec::new();
        for frame in frames {
            for action in self.emulation.transform(frame, &context) {
                if let Action::Forward(frame) | Action::Replace(frame) = action {
                    out.extend_from_slice(frame.as_bytes());
                }
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "stop_tests.rs"]
mod tests;
