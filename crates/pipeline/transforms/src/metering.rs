// roadmap: RM-A3
//! Downstream-direction partial parser that meters while preserving bytes.
//!
//! Implements the parse-for-metering stage of
//! `docs/architecture/02-transform-pipeline.md` and the shadow stream parsing
//! rules of `docs/specs/core/04-metering.md`:
//!
//! - every frame forwards byte-identical as the first action, always;
//! - usage-carrying frames additionally emit one [`UsageObservation`];
//! - malformed or unknown frames emit nothing;
//! - once terminal usage is observed, later frames emit nothing, so one
//!   stream yields at most one observation.
//!
//! Non-streaming bodies are reassembled across chunks up to a named bound so
//! multi-chunk responses still meter; the transform contract has no
//! end-of-stream signal, so extraction is retried on every appended chunk that
//! could close the document — partial JSON never parses, and a complete
//! document yields its observation as soon as its final byte arrives.

use ocp_pipeline_core::{Action, Direction, Frame, Transform, TransformContext, UsageObservation};

use crate::usage::{SharedUsageExtension, extract_from_body, extract_from_event};

/// Maximum bytes reassembled for non-streaming body metering.
///
/// Bodies larger than this bound forward byte-identical but yield no usage
/// observation; metering extraction is skipped rather than buffering without
/// limit. Matches the edge shadow cap in `docs/specs/core/04-metering.md`
/// spirit: parse failure never breaks the stream. Named bound per
/// `.rules/engineering.md`.
pub const MAX_REASSEMBLED_BODY_BYTES: usize = 1024 * 1024;

/// Downstream-direction partial parser that meters while preserving bytes.
pub struct EgressMetering {
    seen_terminal_usage: bool,
    request_model: Option<String>,
    pub(crate) body_buffer: Vec<u8>,
    body_buffer_full: bool,
    extension: Option<SharedUsageExtension>,
}

impl EgressMetering {
    /// Creates an empty per-stream metering transform.
    pub fn new() -> Self {
        Self {
            seen_terminal_usage: false,
            request_model: None,
            body_buffer: Vec::new(),
            body_buffer_full: false,
            extension: None,
        }
    }

    /// Attaches the provider usage extension for this stream
    /// (`docs/architecture/07-provider-plugging.md`): provider-specific
    /// payload extensions and cost fields are the adapter's behavior and
    /// never live in the provider-neutral extraction itself.
    pub fn with_extension(mut self, extension: SharedUsageExtension) -> Self {
        self.extension = Some(extension);
        self
    }

    /// Supplies the model id parsed from the request body.
    ///
    /// Per `docs/specs/core/04-metering.md` the usage record model source is
    /// the request body; several response payloads (Anthropic `message_delta`
    /// among them) never carry a model field. Callers that know the request
    /// model must set it before the first frame, or streaming Anthropic
    /// exchanges can never produce a usage record.
    pub fn set_request_model(&mut self, model: impl Into<String>) {
        self.request_model = Some(model.into());
    }

    /// Returns whether terminal usage has already been observed in this stream.
    pub fn seen_terminal_usage(&self) -> bool {
        self.seen_terminal_usage
    }
}

impl Default for EgressMetering {
    fn default() -> Self {
        Self::new()
    }
}

impl Transform for EgressMetering {
    fn transform(&mut self, frame: Frame, context: &TransformContext) -> Vec<Action> {
        let observation = self.observe(&frame, context);
        if observation.is_some() {
            self.seen_terminal_usage = true;
        }
        let mut actions = vec![Action::Forward(frame)];
        if let Some(observation) = observation {
            actions.push(Action::Emit(observation));
        }
        actions
    }
}

impl EgressMetering {
    fn observe(&mut self, frame: &Frame, context: &TransformContext) -> Option<UsageObservation> {
        if self.seen_terminal_usage || context.direction() != Direction::UpstreamToDownstream {
            return None;
        }
        let protocol = context.protocol();
        match frame {
            Frame::ServerSentEvent(event) => extract_from_event(
                protocol,
                event,
                self.request_model.as_deref(),
                self.extension.as_ref(),
            ),
            Frame::BodyChunk(chunk) => {
                if !self.accumulate(chunk.as_bytes()) {
                    return None;
                }
                extract_from_body(
                    protocol,
                    &self.body_buffer,
                    self.request_model.as_deref(),
                    self.extension.as_ref(),
                )
            }
            Frame::Headers(_) => None,
        }
    }

    /// Appends body bytes to the bounded reassembly buffer and returns whether
    /// the buffer may now hold a complete body worth parsing.
    ///
    /// Past the cap the buffer is freed for good: the body still forwards
    /// byte-identical, only metering extraction is impossible for it. A usage
    /// body is a JSON object, so only a chunk whose last non-whitespace byte
    /// is `}` can complete one; every other chunk skips the full parse.
    pub(crate) fn accumulate(&mut self, bytes: &[u8]) -> bool {
        if self.body_buffer_full {
            return false;
        }
        if self.body_buffer.len() + bytes.len() > MAX_REASSEMBLED_BODY_BYTES {
            self.body_buffer_full = true;
            self.body_buffer = Vec::new();
            return false;
        }
        self.body_buffer.extend_from_slice(bytes);
        bytes.trim_ascii_end().last() == Some(&b'}')
    }
}
