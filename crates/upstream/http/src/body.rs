use std::time::Duration;

use ocp_upstream_contract::{ModelCatalog, UpstreamError};

use crate::error::classify_transport_error;

/// Bound on error bodies read for classification; larger bodies are truncated
/// because classification keys on the status code alone.
const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;

/// Bound on successful `/v1/models` and `/v1/usage` bodies. Neither endpoint
/// is streaming, so unbounded reads would let a hostile or broken upstream
/// exhaust proxy memory; the catalog is models.dev-shaped JSON far below this
/// ceiling. `TBD: tune against production catalog size`.
const MAX_METER_BODY_BYTES: usize = 4 * 1024 * 1024;

/// Bound on the total time spent reading an error body for classification.
/// Failover must not wait on a stalled upstream: docs/specs/core/02-key-pool.md
/// treats error statuses as triggers to move on, and classification keys on
/// the status code, so an unreadable body must never delay it.
const ERROR_BODY_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Reads at most 16 KiB of an error response body within 5 seconds.
///
/// Truncation, timeout, or read failure is non-fatal because the status code
/// already determines the error class.
pub async fn read_bounded_body(response: &mut reqwest::Response) -> Vec<u8> {
    let deadline = tokio::time::Instant::now() + ERROR_BODY_READ_TIMEOUT;
    let mut body = Vec::new();
    loop {
        let remaining = MAX_ERROR_BODY_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        match tokio::time::timeout_at(deadline, response.chunk()).await {
            Ok(Ok(Some(chunk))) => body.extend_from_slice(&chunk[..chunk.len().min(remaining)]),
            // End of body, read failure, or timeout: classification keys on
            // the status code, so whatever was gathered suffices.
            _ => break,
        }
    }
    body
}

/// Reads a full non-streaming meter-endpoint body, failing when the payload
/// exceeds 4 MiB. Network input is untrusted, so
/// successful catalog and usage bodies never buffer unboundedly.
pub async fn read_bounded_meter_body(
    response: &mut reqwest::Response,
) -> Result<Vec<u8>, UpstreamError> {
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if body.len().saturating_add(chunk.len()) > MAX_METER_BODY_BYTES {
                    return Err(UpstreamError::MalformedResponse);
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => return Ok(body),
            Err(error) => return Err(classify_transport_error(&error)),
        }
    }
}

/// Wraps catalog bytes unchanged, rejecting a payload that is not JSON.
///
/// The catalog is a byte-identical pass-through, but the boundary still
/// validates that the payload is JSON at all before caching it.
pub fn catalog_from_json(bytes: Vec<u8>) -> Result<ModelCatalog, UpstreamError> {
    if serde_json::from_slice::<serde_json::Value>(&bytes).is_err() {
        return Err(UpstreamError::MalformedResponse);
    }
    Ok(ModelCatalog::from_bytes(bytes))
}
