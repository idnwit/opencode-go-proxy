//! Wire-level helpers: bounded error-body reads and response-head shaping.

use ocp_upstream_contract::{UpstreamHeader, UpstreamResponseHead};

/// Bound on error bodies read for classification; larger bodies are truncated
/// because classification keys on the status code alone.
const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;

/// Hop-by-hop headers stripped from upstream response heads before they enter
/// the proxy; forwarding them downstream would corrupt the downstream hop.
const HOP_BY_HOP_HEADERS: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Reads at most [`MAX_ERROR_BODY_BYTES`] of an error response body for
/// typed shape validation; truncation or read failure is non-fatal
/// because the status code already determines the error class.
pub(crate) async fn read_bounded_body(response: &mut reqwest::Response) -> Vec<u8> {
    let mut body = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let remaining = MAX_ERROR_BODY_BYTES.saturating_sub(body.len());
        if remaining == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
    }
    body
}

/// Builds the contract response head, stripping hop-by-hop headers.
pub(crate) fn response_head(response: &reqwest::Response) -> UpstreamResponseHead {
    let headers = response
        .headers()
        .iter()
        .filter(|(name, _)| {
            !HOP_BY_HOP_HEADERS.contains(&name.as_str().to_ascii_lowercase().as_str())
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
