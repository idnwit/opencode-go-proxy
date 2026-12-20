// roadmap: RM-B4
//! Upstream error classification for key-pool failover decisions.
//!
//! Classification follows `docs/specs/core/02-key-pool.md`: `429`, `5xx`,
//! and connection errors trigger failover; `401`/`403` mark the credential
//! invalid; other `4xx` pass through to the downstream unchanged. local-openai
//! error bodies follow the OpenAI envelope
//! (`docs/specs/providers/03-local-openai.md` error shapes); classification keys
//! on the status code alone, so bodies are never parsed here.

use ocp_upstream_contract::UpstreamError;

/// Maps a response status to a failover-relevant error class, or `None` when
/// the response must pass through to the downstream as a normal exchange.
pub(crate) fn classify_error_status(status: u16) -> Option<UpstreamError> {
    match status {
        401 | 403 => Some(UpstreamError::InvalidCredential),
        429 => Some(UpstreamError::RateLimited),
        500..=599 => Some(UpstreamError::ServerError),
        _ => None,
    }
}

/// Classifies a transport failure before or during a response.
///
/// Connect and timeout failures mean the upstream never answered, so they
/// are network-class failover triggers. Decode, body, and builder failures
/// mean the exchange was established but the response boundary broke: they
/// are response errors, not evidence that the key is unhealthy.
pub(crate) fn classify_transport_error(error: &reqwest::Error) -> UpstreamError {
    if error.is_connect() || error.is_timeout() {
        UpstreamError::Unreachable
    } else {
        UpstreamError::MalformedResponse
    }
}
