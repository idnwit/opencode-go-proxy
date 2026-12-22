use ocp_upstream_contract::UpstreamError;

/// Classifies a transport failure before or during a response.
///
/// Connect and timeout failures mean the upstream never answered, so they are
/// network-class: docs/specs/core/02-key-pool.md treats connection errors as
/// failover triggers with the 60-second cooldown. Decode, body, and builder
/// failures mean the exchange was established but the response boundary
/// broke: they are response errors, not evidence that the key is unhealthy,
/// so they must not feed key cooldown decisions as network failures.
pub(crate) fn classify_transport_error(error: &reqwest::Error) -> UpstreamError {
    if error.is_connect() || error.is_timeout() {
        UpstreamError::Unreachable
    } else {
        UpstreamError::MalformedResponse
    }
}
