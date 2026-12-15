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

use ocp_pipeline_core::{Action, Direction, Frame, Transform, TransformContext, UsageObservation};

use crate::usage::{extract_from_body, extract_from_event};

/// Downstream-direction partial parser that meters while preserving bytes.
pub struct EgressMetering {
    seen_terminal_usage: bool,
}

impl EgressMetering {
    /// Creates an empty per-stream metering transform.
    pub fn new() -> Self {
        Self {
            seen_terminal_usage: false,
        }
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
    fn observe(&self, frame: &Frame, context: &TransformContext) -> Option<UsageObservation> {
        if self.seen_terminal_usage || context.direction() != Direction::UpstreamToDownstream {
            return None;
        }
        match frame {
            Frame::ServerSentEvent(event) => extract_from_event(context.protocol(), event),
            Frame::BodyChunk(chunk) => extract_from_body(context.protocol(), chunk.as_bytes()),
            Frame::Headers(_) => None,
        }
    }
}
