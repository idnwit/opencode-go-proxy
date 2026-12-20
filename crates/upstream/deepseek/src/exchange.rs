// roadmap: RM-A6
//! The live streaming exchange over one upstream response body.

use ocp_upstream_contract::{UpstreamError, UpstreamExchange};

use crate::error::classify_transport_error;

/// One live DeepSeek response body stream.
///
/// Body bytes pass through untouched: SSE framing and event translation are
/// the pipeline layer's job, never the adapter's.
pub struct DeepSeekExchange {
    response: Option<reqwest::Response>,
    finished: bool,
}

impl DeepSeekExchange {
    /// Creates an exchange over an already-accepted streaming response.
    pub(crate) fn new(response: reqwest::Response) -> Self {
        Self {
            response: Some(response),
            finished: false,
        }
    }

    /// Returns whether the stream has reached end-of-body or terminated.
    pub(crate) fn finished(&self) -> bool {
        self.finished
    }
}

impl UpstreamExchange for DeepSeekExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        if self.finished() {
            return Ok(None);
        }
        let Some(response) = self.response.as_mut() else {
            self.finished = true;
            return Ok(None);
        };
        match response.chunk().await {
            Ok(Some(bytes)) => Ok(Some(bytes.to_vec())),
            Ok(None) => {
                self.finished = true;
                self.response = None;
                Ok(None)
            }
            Err(error) => {
                self.finished = true;
                self.response = None;
                Err(classify_transport_error(&error))
            }
        }
    }

    async fn cancel(mut self) -> Result<(), UpstreamError> {
        // Dropping the response aborts the underlying connection read; there
        // is no upstream-facing cancel handshake for these endpoints.
        self.response = None;
        self.finished = true;
        Ok(())
    }
}
