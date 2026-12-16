//! Upstream error classification for key-pool failover decisions.
//!
//! Classification follows docs/specs/core/02-key-pool.md:
//! `429`, `5xx`, and connection errors trigger failover; `401`/`403` mark the
//! credential invalid; other `4xx` pass through to the downstream unchanged.

use ocp_upstream_contract::UpstreamError;
use serde::Deserialize;

/// The typed entitlement rejection body documented in
/// docs/specs/providers/01-opencode-go.md ("Error shapes").
#[derive(Debug, Deserialize)]
pub(crate) struct EntitlementEnvelope {
    #[serde(rename = "type")]
    kind: String,
    error: EntitlementErrorBody,
}

#[derive(Debug, Deserialize)]
struct EntitlementErrorBody {
    #[serde(rename = "type")]
    kind: String,
    #[allow(dead_code, reason = "message is validated but carried nowhere yet")]
    message: String,
}

impl EntitlementEnvelope {
    /// Returns whether the body matches the documented entitlement shape exactly.
    pub(crate) fn is_entitlement_error(&self) -> bool {
        self.kind == "error" && self.error.kind == "EntitlementError"
    }
}

/// Parses a `403` response body as the typed `EntitlementError` envelope.
///
/// The contract error taxonomy is flat, so the entitlement detail currently
/// only confirms the classification; the message itself is intentionally
/// dropped because provider messages can echo request context.
pub(crate) fn parse_entitlement_envelope(body: &[u8]) -> Option<EntitlementEnvelope> {
    let envelope: EntitlementEnvelope = serde_json::from_slice(body).ok()?;
    envelope.is_entitlement_error().then_some(envelope)
}

/// Maps a response status to a failover-relevant error class, or `None` when
/// the response must pass through to the downstream as a normal exchange.
///
/// `403` classifies as invalid-credential whether or not the entitlement body
/// parses: docs/specs/core/02-key-pool.md failover rule 5 keys on the status.
/// The body parse distinguishes a well-formed provider rejection from an
/// unrecognized `403` shape for future detail propagation.
pub(crate) fn classify_error_status(status: u16, body: &[u8]) -> Option<UpstreamError> {
    match status {
        401 => Some(UpstreamError::InvalidCredential),
        403 => {
            let _entitlement = parse_entitlement_envelope(body);
            Some(UpstreamError::InvalidCredential)
        }
        429 => Some(UpstreamError::RateLimited),
        500..=599 => Some(UpstreamError::ServerError),
        _ => None,
    }
}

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
