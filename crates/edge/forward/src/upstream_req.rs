//! Upstream request construction through the pipeline rewrite transform.
//!
//! The transform of `crates/pipeline/transforms` owns the rewrite rules of
//! docs/specs/core/01-downstream-api.md: path prefixing, session injection,
//! and the sanctioned `stream_options.include_usage` body edit. Because the
//! upstream contract is structured (path, headers, session, and credential are
//! first-class fields rather than a raw byte stream), the rewrite runs over a
//! synthesized request-head block and the result is parsed back into the
//! structured shape. Credential injection itself happens at the upstream
//! adapter: secrets never travel inside header vectors.

use ocp_edge_api::{ErrorCode, InferenceRequest, ProxyError};
use ocp_pipeline_core::{
    Action, Direction, Frame, HeaderBlock, SecretHeader, Transform, TransformContext,
};
use ocp_pipeline_transforms::IngressRewrite;
use ocp_upstream_contract::{UpstreamHeader, UpstreamRequest};

/// Headers managed structurally by the upstream adapter or the transport:
/// they never pass through as plain upstream headers.
const MANAGED_HEADERS: [&str; 8] = [
    "authorization",
    "x-opencode-session",
    "user-agent",
    "host",
    "connection",
    "content-length",
    "transfer-encoding",
    "keep-alive",
];

/// Builds one pass-through upstream request for one selected key.
///
/// `session` is the upstream session id (client-supplied or synthesized) and
/// `upstream_secret` the selected key material, carried in the transform
/// context only for the duration of the rewrite. The downstream credential
/// never appears: the `Authorization` header is never part of the input head.
pub(crate) fn build_upstream_request(
    request: &InferenceRequest,
    rewrite: &mut IngressRewrite,
    session: &str,
    upstream_secret: &str,
) -> Result<UpstreamRequest, ProxyError> {
    let context = TransformContext::new(
        Direction::DownstreamToUpstream,
        request.protocol(),
        Some(session.to_owned()),
        Some(SecretHeader::new(upstream_secret.to_owned())),
    );

    let head_bytes = synthesize_head(request);
    let actions = rewrite.transform(
        Frame::Headers(HeaderBlock::from_bytes(head_bytes)),
        &context,
    );
    let rewritten_head = actions
        .into_iter()
        .find_map(frame_bytes)
        .unwrap_or_else(|| synthesize_head(request));
    let (path, headers) =
        parse_rewritten_head(&rewritten_head).unwrap_or_else(|| fallback_parts(request));

    let body_actions = rewrite.transform(
        Frame::BodyChunk(ocp_pipeline_core::BodyChunk::from_bytes(
            request.body().to_vec(),
        )),
        &context,
    );
    let body = body_actions
        .into_iter()
        .find_map(frame_bytes)
        .unwrap_or_else(|| request.body().to_vec());

    let user_agent = request
        .headers()
        .iter()
        .find(|h| h.name().eq_ignore_ascii_case("user-agent"))
        .map(|h| h.value().to_owned())
        .unwrap_or_default();

    UpstreamRequest::new(path, headers, body, session.to_owned(), user_agent).map_err(|e| {
        tracing::warn!(
            code = e.code(),
            "rewritten upstream request rejected at boundary"
        );
        ProxyError::new(
            ErrorCode::ValidationError,
            "downstream headers cannot be represented upstream",
        )
    })
}

fn frame_bytes(action: Action) -> Option<Vec<u8>> {
    match action {
        Action::Forward(frame) | Action::Replace(frame) => Some(frame.as_bytes().to_vec()),
        Action::Emit(_) | Action::Drop => None,
    }
}

/// Synthesizes the HTTP/1-style request-head block the rewrite transform
/// operates on. Credential headers are never part of it: the transform reads
/// the secret from its context.
fn synthesize_head(request: &InferenceRequest) -> Vec<u8> {
    let mut head = String::with_capacity(256);
    head.push_str("POST ");
    head.push_str(request.path());
    head.push_str(" HTTP/1.1\r\n");
    for header in request.headers() {
        if header.name().eq_ignore_ascii_case("authorization") {
            continue;
        }
        head.push_str(header.name());
        head.push_str(": ");
        head.push_str(header.value());
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    head.into_bytes()
}

/// Parses a rewritten head block back into upstream path plus pass-through
/// headers, dropping transport- and credential-managed headers.
fn parse_rewritten_head(bytes: &[u8]) -> Option<(String, Vec<UpstreamHeader>)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    let request_line = lines.next()?;
    let target = request_line.split(' ').nth(1)?;
    if !target.starts_with('/') {
        return None;
    }
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let name = name.trim();
        if MANAGED_HEADERS.contains(&name.to_ascii_lowercase().as_str()) {
            continue;
        }
        headers.push(UpstreamHeader::new(
            name.to_owned(),
            value.trim().to_owned(),
        ));
    }
    Some((target.to_owned(), headers))
}

/// Structural fallback when the synthesized head cannot round-trip: identity
/// path, managed headers dropped. Rewrite is best-effort and never blocks
/// forwarding (docs/architecture/02-transform-pipeline.md).
fn fallback_parts(request: &InferenceRequest) -> (String, Vec<UpstreamHeader>) {
    let headers = request
        .headers()
        .iter()
        .filter(|h| !MANAGED_HEADERS.contains(&h.name().to_ascii_lowercase().as_str()))
        .map(|h| UpstreamHeader::new(h.name().to_owned(), h.value().to_owned()))
        .collect();
    (request.path().to_owned(), headers)
}

/// Extracts the exact request model id from the downstream body, tolerantly.
///
/// The model is a request-body field per docs/specs/core/04-metering.md; a
/// body that is not one JSON object with a string `model` yields `None`, and
/// forwarding is never affected.
pub(crate) fn extract_model(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    value
        .get("model")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}
