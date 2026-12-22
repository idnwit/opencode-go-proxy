// roadmap: RM-A6
//! The live streaming exchange over one upstream response body.

use ocp_upstream_contract::{UpstreamError, UpstreamExchange};
use ocp_upstream_http::RawExchange;

/// One live DeepSeek response body stream; bytes pass through untouched.
pub struct DeepSeekExchange(RawExchange);

impl DeepSeekExchange {
    /// Creates an exchange over an already-accepted streaming response.
    pub(crate) fn new(response: reqwest::Response) -> Self {
        Self(RawExchange::new(response))
    }
}

impl UpstreamExchange for DeepSeekExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        self.0.next_chunk().await
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        self.0.cancel().await
    }
}
