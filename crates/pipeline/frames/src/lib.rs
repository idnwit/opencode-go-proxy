#![doc = include_str!("../README.md")]

mod machine;

#[cfg(test)]
mod tests;

use machine::{SseSplitter, chunk_bounds};
use ocp_pipeline_core::{BodyChunk, Frame};

/// The transport framing mode selected for one response body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameDecoderMode {
    /// Bytes are split only into bounded body chunks.
    BodyChunks,
    /// Bytes are split into complete server-sent events.
    ServerSentEvents,
}

/// A sans-I/O decoder that turns ordered bytes into ordered frames.
///
/// The decoder is synchronous and pure: feed bytes with [`FrameDecoder::accept`],
/// collect completed frames, and call [`FrameDecoder::finish`] at end of input.
/// It never performs I/O, never blocks, and tolerates partial input split at
/// arbitrary byte positions.
pub struct FrameDecoder {
    mode: FrameDecoderMode,
    splitter: SseSplitter,
}

impl FrameDecoder {
    /// Creates an empty decoder for one exchange.
    pub fn new(mode: FrameDecoderMode) -> Self {
        Self {
            mode,
            splitter: SseSplitter::new(),
        }
    }

    /// Returns the selected framing mode.
    pub fn mode(&self) -> FrameDecoderMode {
        self.mode
    }

    /// Returns the number of bytes held while waiting for a complete frame.
    pub fn buffered_len(&self) -> usize {
        match self.mode {
            FrameDecoderMode::BodyChunks => 0,
            FrameDecoderMode::ServerSentEvents => self.splitter.buffered_len(),
        }
    }

    /// Accepts transport bytes and returns every frame completed by them.
    ///
    /// In `BodyChunks` mode every accepted byte is emitted immediately in
    /// bounded chunks. In `ServerSentEvents` mode frames complete only at
    /// blank-line event boundaries.
    pub fn accept(&mut self, bytes: &[u8]) -> Vec<Frame> {
        match self.mode {
            FrameDecoderMode::BodyChunks => chunk_bounds(bytes.len())
                .into_iter()
                .map(|(start, end)| {
                    Frame::BodyChunk(BodyChunk::from_bytes(bytes[start..end].to_vec()))
                })
                .collect(),
            FrameDecoderMode::ServerSentEvents => self
                .splitter
                .feed(bytes)
                .into_iter()
                .map(Frame::ServerSentEvent)
                .collect(),
        }
    }

    /// Finishes the stream and returns frames completed by end-of-input.
    ///
    /// In `ServerSentEvents` mode trailing bytes never terminated by a blank
    /// line are emitted as one best-effort partial frame, so every upstream
    /// byte is preserved byte-identical.
    pub fn finish(&mut self) -> Vec<Frame> {
        match self.mode {
            FrameDecoderMode::BodyChunks => Vec::new(),
            FrameDecoderMode::ServerSentEvents => self
                .splitter
                .finish()
                .into_iter()
                .map(Frame::ServerSentEvent)
                .collect(),
        }
    }
}
