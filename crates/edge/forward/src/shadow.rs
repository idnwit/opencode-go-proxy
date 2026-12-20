//! The shadow metering parser state for one exchange.
//!
//! Metering parses a copy of upstream bytes and never influences forwarding
//! (docs/specs/core/04-metering.md shadow stream parsing): incremental SSE
//! splitting for streams, capped accumulation for non-streaming bodies so
//! usage extraction sees complete JSON documents.

use ocp_pipeline_core::{
    Action, Direction, Frame, ProtocolFamily, Transform, TransformContext, UsageObservation,
};
use ocp_pipeline_frames::{FrameDecoder, FrameDecoderMode};
use ocp_pipeline_transforms::{EgressMetering, SharedUsageExtension};

use crate::NONSTREAM_SHADOW_CAP;

/// Per-exchange metering state. Forwarded bytes never pass through it.
pub(crate) struct MeterShadow {
    is_sse: bool,
    protocol: ProtocolFamily,
    decoder: FrameDecoder,
    metering: EgressMetering,
    observation: Option<UsageObservation>,
    shadow_body: Vec<u8>,
}

impl MeterShadow {
    pub(crate) fn new(
        is_sse: bool,
        protocol: ProtocolFamily,
        request_model: Option<&str>,
        extension: Option<SharedUsageExtension>,
    ) -> Self {
        let mode = if is_sse {
            FrameDecoderMode::ServerSentEvents
        } else {
            FrameDecoderMode::BodyChunks
        };
        let mut metering = EgressMetering::new();
        if let Some(extension) = extension {
            metering = metering.with_extension(extension);
        }
        // docs/specs/core/04-metering.md: the record model source is the
        // request body; Anthropic response payloads never carry one, so the
        // transform needs it up front or streaming Anthropic exchanges can
        // never produce a complete record.
        if let Some(model) = request_model {
            metering.set_request_model(model);
        }
        Self {
            is_sse,
            protocol,
            decoder: FrameDecoder::new(mode),
            metering,
            observation: None,
            shadow_body: Vec::new(),
        }
    }

    /// Feeds one forwarded chunk into the shadow copy.
    pub(crate) fn accept(&mut self, chunk: &[u8]) {
        if self.is_sse {
            for frame in self.decoder.accept(chunk) {
                self.observe(frame);
            }
        } else if self.shadow_body.len() + chunk.len() <= NONSTREAM_SHADOW_CAP {
            self.shadow_body.extend_from_slice(chunk);
        }
    }

    /// Ends the stream: trailing SSE frames complete, and accumulated
    /// non-streaming bytes parse as one document.
    pub(crate) fn finish(&mut self) {
        if self.is_sse {
            for frame in self.decoder.finish() {
                self.observe(frame);
            }
        } else if !self.shadow_body.is_empty() {
            let bytes = std::mem::take(&mut self.shadow_body);
            self.observe(Frame::BodyChunk(ocp_pipeline_core::BodyChunk::from_bytes(
                bytes,
            )));
        }
    }

    fn observe(&mut self, frame: Frame) {
        let context = TransformContext::new(Direction::UpstreamToDownstream, self.protocol, None);
        for action in self.metering.transform(frame, &context) {
            if let Action::Emit(observation) = action {
                self.observation = Some(observation);
            }
        }
    }

    /// Returns the terminal usage observation when one was seen.
    pub(crate) fn observation(&self) -> Option<&UsageObservation> {
        self.observation.as_ref()
    }
}
