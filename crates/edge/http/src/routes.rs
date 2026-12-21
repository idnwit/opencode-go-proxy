//! Inference route wiring: downstream HTTP transport events translated into
//! edge-api contract inputs, and contract outputs performed back.
//!
//! Routes implement docs/specs/core/01-downstream-api.md: the three
//! pass-through protocol families, bearer extraction, hop-by-hop removal,
//! per-event streaming without buffering, and the upstream-shaped error
//! envelope for proxy-generated failures. Any other path is axum's default
//! `404`, which never contacts upstream (spec rule 2).

use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{HeaderMap, Response, StatusCode, Uri};
use axum::response::IntoResponse;
use axum::routing::{Router, get, post};
use bytes::Bytes;
use futures_util::StreamExt;
use ocp_edge_api::{
    DownstreamCredential, DownstreamHeader, ErrorCode, ErrorEnvelope, InferenceExchange,
    InferenceHandler, InferenceRequest, ProxyError,
};
use ocp_pipeline_core::ProtocolFamily;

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
        || lower == "x-api-key"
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

/// Builds the inference router over a concrete forwarding handler.
///
/// The router serves inference and model-discovery routes only; admin actions live in the
/// console htmx UI and `/proxy/*` lives with the account core. The handler
/// stays concrete through routing; axum erases only its own state type.
pub fn inference_router<H>(handler: Arc<H>) -> Router
where
    H: InferenceHandler + Send + Sync + 'static,
    H::Exchange: InferenceExchange + Send + 'static,
{
    Router::new()
        .route("/openai/v1/models", get(catalog::<H>))
        .route("/anthropic/v1/messages", post(inference::<H>))
        .route("/openai/v1/responses", post(inference::<H>))
        .route("/openai/v1/chat/completions", post(inference::<H>))
        .with_state(handler)
}

fn protocol_for(path: &str) -> Option<ProtocolFamily> {
    match path {
        "/anthropic/v1/messages" => Some(ProtocolFamily::AnthropicMessages),
        "/openai/v1/responses" => Some(ProtocolFamily::OpenAiResponses),
        "/openai/v1/chat/completions" => Some(ProtocolFamily::OpenAiChatCompletions),
        _ => None,
    }
}

async fn inference<H>(
    State(handler): State<Arc<H>>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body>
where
    H: InferenceHandler + Send + Sync + 'static,
    H::Exchange: InferenceExchange + Send + 'static,
{
    let Some(protocol) = protocol_for(uri.path()) else {
        return proxy_error_response(ProxyError::new(
            ErrorCode::ValidationError,
            "unknown inference path",
        ));
    };
    let Some(credential) = downstream_credential(&headers) else {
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
    match handler.open(request).await {
        Ok(exchange) => streaming_response(exchange),
        Err(error) => proxy_error_response(error),
    }
}

/// Extracts the downstream credential without validating it; validation is
/// the service's authentication stage. Bearer is canonical; `x-api-key` is
/// the Anthropic SDK alternative and loses when both are present.
fn downstream_credential(headers: &HeaderMap) -> Option<String> {
    bearer(headers).or_else(|| header_value(headers, "x-api-key"))
}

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
///
/// The stream owns the exchange: dropping the stream — downstream disconnect
/// — drops the exchange and cancels upstream. Exchange errors surface as one
/// terminal `Err` stream item, so the transport aborts the response body
/// instead of presenting silent truncation as a clean EOF.
fn streaming_response<E>(exchange: E) -> Response<Body>
where
    E: InferenceExchange + Send + 'static,
{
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
    let stream = futures_util::stream::unfold(Some(exchange), |state: Option<E>| async move {
        let mut exchange = state?;
        match exchange.next_chunk().await {
            Ok(Some(chunk)) => Some((Ok::<Vec<u8>, ProxyError>(chunk), Some(exchange))),
            Ok(None) => None,
            Err(error) => Some((Err(error), None)),
        }
    })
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
        // validation fails closed as 503 when the console service is unreachable.
        ErrorCode::ConsoleServiceUnreachableError => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::UpstreamUnreachableError => StatusCode::BAD_GATEWAY,
        ErrorCode::ValidationError => StatusCode::BAD_REQUEST,
    };
    let envelope = ErrorEnvelope::from_error(&error);
    let body = serde_json::to_vec(&envelope).unwrap_or_else(|_| {
        b"{\"type\":\"error\",\"error\":{\"type\":\"Error\",\"message\":\"internal\"}}".to_vec()
    });
    (status, [("content-type", "application/json")], body).into_response()
}

async fn catalog<H>(State(handler): State<Arc<H>>, headers: HeaderMap) -> Response<Body>
where
    H: InferenceHandler + Send + Sync + 'static,
{
    let Some(credential) = downstream_credential(&headers) else {
        return proxy_error_response(ProxyError::new(
            ErrorCode::UnauthenticatedError,
            "missing or unknown downstream key",
        ));
    };
    match handler.catalog(&credential).await {
        Ok(bytes) => ([("content-type", "application/json")], bytes).into_response(),
        Err(error) => proxy_error_response(error),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use futures_util::StreamExt;
    use ocp_edge_api::InferenceResponseHead;

    use super::*;

    struct FailingExchange {
        head: InferenceResponseHead,
        chunks: VecDeque<Vec<u8>>,
        yielded_error: bool,
    }

    impl InferenceExchange for FailingExchange {
        fn head(&self) -> &InferenceResponseHead {
            &self.head
        }

        async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError> {
            if let Some(chunk) = self.chunks.pop_front() {
                return Ok(Some(chunk));
            }
            if self.yielded_error {
                return Ok(None);
            }
            self.yielded_error = true;
            Err(ProxyError::new(
                ErrorCode::UpstreamUnreachableError,
                "stream broke mid-body",
            ))
        }

        async fn cancel(self) -> Result<(), ProxyError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn exchange_errors_surface_as_stream_failure_not_eof() {
        let exchange = FailingExchange {
            head: InferenceResponseHead::new(200, vec![]),
            chunks: VecDeque::from([b"data: one\n\n".to_vec()]),
            yielded_error: false,
        };
        let frames: Vec<_> = streaming_response(exchange)
            .into_body()
            .into_data_stream()
            .collect()
            .await;
        assert_eq!(frames.len(), 2, "one chunk then one terminal error");
        assert_eq!(
            frames[0].as_ref().expect("chunk").as_ref(),
            b"data: one\n\n"
        );
        assert!(
            frames[1].is_err(),
            "exchange error surfaces as a stream error item, never silent EOF"
        );
    }
}
