//! Wire-level helpers: bounded body reads and response-head shaping.

use std::time::Duration;

use ocp_upstream_contract::{UpstreamError, UpstreamHeader, UpstreamResponseHead};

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

/// Hop-by-hop headers stripped from upstream response heads before they enter
/// the proxy; forwarding them downstream would corrupt the downstream hop.
/// `connection`-nominated headers are stripped additionally per response.
const HOP_BY_HOP_HEADERS: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Reads at most [`MAX_ERROR_BODY_BYTES`] of an error response body for
/// typed shape validation, bounded in total time by
/// [`ERROR_BODY_READ_TIMEOUT`]; truncation, timeout, or read failure is
/// non-fatal because the status code already determines the error class.
pub(crate) async fn read_bounded_body(response: &mut reqwest::Response) -> Vec<u8> {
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
/// exceeds [`MAX_METER_BODY_BYTES`]. Network input is untrusted, so
/// successful catalog and usage bodies never buffer unboundedly.
pub(crate) async fn read_bounded_meter_body(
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
            Err(error) => return Err(crate::error::classify_transport_error(&error)),
        }
    }
}

/// Collects the lowercased header names nominated by `connection` headers.
///
/// RFC 9110 section 7.6.1: senders may nominate additional hop-by-hop header
/// fields in the `connection` header value, and proxies must strip those
/// fields before forwarding.
fn connection_nominated_headers(response: &reqwest::Response) -> Vec<String> {
    let mut nominated = Vec::new();
    for value in response.headers().get_all("connection") {
        if let Ok(text) = value.to_str() {
            for token in text.split(',') {
                let token = token.trim().to_ascii_lowercase();
                if !token.is_empty() {
                    nominated.push(token);
                }
            }
        }
    }
    nominated
}

/// Builds the contract response head, stripping hop-by-hop headers.
pub(crate) fn response_head(response: &reqwest::Response) -> UpstreamResponseHead {
    let nominated = connection_nominated_headers(response);
    let headers = response
        .headers()
        .iter()
        .filter(|(name, _)| {
            let lower = name.as_str().to_ascii_lowercase();
            !HOP_BY_HOP_HEADERS.contains(&lower.as_str()) && !nominated.contains(&lower)
        })
        .map(|(name, value)| {
            UpstreamHeader::new(
                name.as_str().to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    UpstreamResponseHead::new(response.status().as_u16(), headers)
}
