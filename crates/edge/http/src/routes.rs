//! Inference route wiring: downstream HTTP transport events translated into
//! edge-api contract inputs, and contract outputs performed back.
//!
//! Routes implement docs/specs/core/01-downstream-api.md: the three
//! pass-through protocol families, bearer extraction, hop-by-hop removal,
//! per-event streaming without buffering, and the upstream-shaped error
//! envelope for proxy-generated failures. Any other path is axum's default
//! `404`, which never contacts upstream (spec rule 2).

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Response, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::{Router, post};
use bytes::Bytes;
use futures_util::StreamExt;
use ocp_edge_api::{
    DownstreamCredential, DownstreamHeader, ErrorCode, ErrorEnvelope, InferenceRequest, ProxyError,
};
use ocp_pipeline_core::ProtocolFamily;

use crate::types::InferenceOpen;

/// Transport-managed headers beyond the RFC 7230 §6.1 hop-by-hop list that
/// never enter the pass-through set; they are recomputed per leg
/// (docs/specs/core/01-downstream-api.md header rule 2).
const TRANSPORT_MANAGED: [&str; 2] = ["content-length", "host"];

/// True when a header never crosses the downstream boundary: static or
/// `Connection`-nominated hop-by-hop (RFC 7230 §6.1), transport-managed, or
/// consumed structurally by the proxy itself.
fn stripped_downstream(name: &str, nominated: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    ocp_edge_api::hop::is_stripped(&lower, nominated)
        || TRANSPORT_MANAGED.contains(&lower.as_str())
        || lower == "authorization"
        || lower == "x-opencode-session"
}

/// Collects RFC 7230 §6.1 `Connection` nominations from a header map.
fn nominations(headers: &HeaderMap) -> Vec<String> {
    ocp_edge_api::hop::connection_nominations(
        headers
            .get_all("connection")
            .iter()
            .filter_map(|value| value.to_str().ok()),
    )
}

/// Builds the inference router over the type-erased open operation.
///
/// The router merges cleanly: composition roots add admin routes with
/// `Router::merge` before serving, keeping admin wiring out of this crate
/// while the ownership of the admin service lands elsewhere.
pub fn inference_router(open: InferenceOpen) -> Router {
    Router::new()
        .route("/anthropic/v1/messages", post(inference))
        .route("/openai/v1/responses", post(inference))
        .route("/openai/v1/chat/completions", post(inference))
        .with_state(open)
}

fn protocol_for(path: &str) -> Option<ProtocolFamily> {
    match path {
        "/anthropic/v1/messages" => Some(ProtocolFamily::AnthropicMessages),
        "/openai/v1/responses" => Some(ProtocolFamily::OpenAiResponses),
        "/openai/v1/chat/completions" => Some(ProtocolFamily::OpenAiChatCompletions),
        _ => None,
    }
}

async fn inference(
    State(open): State<InferenceOpen>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    let Some(protocol) = protocol_for(uri.path()) else {
        return proxy_error_response(ProxyError::new(
            ErrorCode::ValidationError,
            "unknown inference path",
        ));
    };
    let Some(credential) = bearer(&headers) else {
        return proxy_error_response(ProxyError::new(
            ErrorCode::UnauthenticatedError,
            "missing or unknown downstream key",
        ));
    };
    let session = header_value(&headers, "x-opencode-session");
    let pass_headers = pass_through_headers(&headers);
    // The request target includes the query string. Real clients use it —
    // Claude Code calls `/v1/messages?beta=true` — and pass-through means the
    // upstream observes the same target suffix, not just the bare path.
    let target = uri
        .path_and_query()
        .map(|target| target.as_str().to_owned())
        .unwrap_or_else(|| uri.path().to_owned());
    let request = match InferenceRequest::new(
        protocol,
        target,
        pass_headers,
        body.to_vec(),
        DownstreamCredential::new(credential),
        session,
    ) {
        Ok(request) => request,
        Err(error) => return proxy_error_response(error),
    };
    match open(request).await {
        Ok(exchange) => streaming_response(exchange),
        Err(error) => proxy_error_response(error),
    }
}

/// Extracts the bearer token without validating it; validation is the
/// service's authentication stage.
fn bearer(headers: &HeaderMap) -> Option<String> {
    let value = headers.get("authorization")?.to_str().ok()?;
    value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
        .map(str::to_owned)
}

fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name)?.to_str().ok().map(str::to_owned)
}

fn pass_through_headers(headers: &HeaderMap) -> Vec<DownstreamHeader> {
    let nominated = nominations(headers);
    headers
        .iter()
        .filter(|(name, _)| !stripped_downstream(name.as_str(), &nominated))
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|v| DownstreamHeader::new(name.as_str().to_owned(), v.to_owned()))
        })
        .collect()
}

/// Streams the exchange byte-identical with no full-response buffering: every
/// upstream chunk becomes one body frame as it arrives
/// (docs/specs/core/01-downstream-api.md streaming rule 1).
fn streaming_response(exchange: crate::ErasedExchange) -> Response<Body> {
    let head = exchange.head();
    let status = StatusCode::from_u16(head.status()).unwrap_or(StatusCode::BAD_GATEWAY);
    let nominated = ocp_edge_api::hop::connection_nominations(
        head.headers()
            .iter()
            .filter(|h| h.name().eq_ignore_ascii_case("connection"))
            .map(|h| h.value()),
    );
    let mut builder = Response::builder().status(status);
    for header in head.headers() {
        let lower = header.name().to_ascii_lowercase();
        if ocp_edge_api::hop::is_stripped(&lower, &nominated)
            || TRANSPORT_MANAGED.contains(&lower.as_str())
        {
            continue;
        }
        if let (Ok(name), Ok(value)) = (
            header.name().parse::<axum::http::HeaderName>(),
            header.value().parse::<axum::http::HeaderValue>(),
        ) {
            builder = builder.header(name, value);
        }
    }
    // Exchange failures reach the body stream as errors: hyper then aborts
    // the response mid-body instead of terminating it cleanly, so downstream
    // never mistakes truncation for a complete response.
    let stream = exchange
        .into_stream()
        .map(|chunk| chunk.map(Bytes::from).map_err(axum::Error::new));
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

/// Maps one proxy error to its status and the upstream-shaped error envelope
/// of docs/specs/core/01-downstream-api.md errors rule 2.
fn proxy_error_response(error: ProxyError) -> Response<Body> {
    let status = match error.code() {
        ErrorCode::UnauthenticatedError => StatusCode::UNAUTHORIZED,
        ErrorCode::QuotaExceededError => StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::PoolExhaustedError => StatusCode::SERVICE_UNAVAILABLE,
        // docs/specs/core/06-account-service.md auth-validate rule 5:
        // validation fails closed as 503 when the account service is unreachable.
        ErrorCode::AccountServiceUnreachableError => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::UpstreamUnreachableError => StatusCode::BAD_GATEWAY,
        ErrorCode::ValidationError => StatusCode::BAD_REQUEST,
    };
    let envelope = ErrorEnvelope::from_error(&error);
    let body = serde_json::to_vec(&envelope).unwrap_or_else(|_| {
        b"{\"type\":\"error\",\"error\":{\"type\":\"Error\",\"message\":\"internal\"}}".to_vec()
    });
    (status, [("content-type", "application/json")], body).into_response()
}
