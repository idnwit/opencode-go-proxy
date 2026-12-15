#![doc = include_str!("../README.md")]

use ocp_pipeline_core::Frame;

/// The transport framing mode selected for one response body.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameDecoderMode {
    /// Bytes are split only into bounded body chunks.
    BodyChunks,
    /// Bytes are split into complete server-sent events.
    ServerSentEvents,
}

/// A sans-I/O decoder that turns ordered bytes into ordered frames.
pub struct FrameDecoder {
    mode: FrameDecoderMode,
    buffer: Vec<u8>,
}

impl FrameDecoder {
    /// Creates an empty decoder for one exchange.
    pub fn new(mode: FrameDecoderMode) -> Self {
        Self {
            mode,
            buffer: Vec::new(),
        }
    }

    /// Returns the selected framing mode.
    pub fn mode(&self) -> FrameDecoderMode {
        self.mode
    }

    /// Returns the number of bytes held while waiting for a complete frame.
    pub fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    /// Accepts transport bytes and returns every frame completed by them.
    pub fn accept(&mut self, bytes: &[u8]) -> Vec<Frame> {
        let _ = bytes;
        todo!()
    }

    /// Finishes the stream and returns frames completed by end-of-input.
    pub fn finish(&mut self) -> Vec<Frame> {
        todo!()
    }
}
