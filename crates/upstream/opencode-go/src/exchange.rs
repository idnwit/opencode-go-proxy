//! The live streaming exchange over one upstream response body.

use ocp_upstream_contract::{UpstreamError, UpstreamExchange};
use ocp_upstream_http::RawExchange;

/// One live opencode-go response body stream; bytes pass through untouched.
pub struct OpenCodeGoExchange(RawExchange);

impl OpenCodeGoExchange {
    /// Creates an exchange over an already-accepted streaming response.
    pub(crate) fn new(response: reqwest::Response) -> Self {
        Self(RawExchange::new(response))
    }

    /// Returns whether the stream has reached end-of-body or terminated.
    pub fn finished(&self) -> bool {
        self.0.finished()
    }
}

impl UpstreamExchange for OpenCodeGoExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        self.0.next_chunk().await
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        self.0.cancel().await
    }
}
