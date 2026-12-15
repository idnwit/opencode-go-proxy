//! Machine-admin HTTP transport glue owned by the composition root.
//!
//! `edge/admin` intentionally implements a methodless authenticated service
//! contract. This module is the transport edge named by the admin spec: it
//! validates static bearer keys in middleware, translates HTTP into
//! `AdminRequest`, and writes the non-streaming `AdminResponse` back.

use std::collections::HashSet;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, any};
use ocp_edge_api::{
    AdminHandler, AdminRequest, AdminResponse, DownstreamHeader, ErrorCode, ErrorEnvelope,
    ProxyError,
};

use crate::ProductionAdmin;

/// Machine-admin router state: the service plus static bearer keys.
#[derive(Clone)]
struct AdminState {
    service: Arc<ProductionAdmin>,
    keys: Arc<HashSet<String>>,
}

/// Builds the machine-admin router guarded by static bearer authentication.
pub(crate) fn admin_router(service: Arc<ProductionAdmin>, keys: &[String]) -> Router {
    let state = AdminState {
        service,
        keys: Arc::new(keys.iter().cloned().collect()),
    };
    Router::new()
        .route("/admin/{*path}", any(handle_admin))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_admin_key,
        ))
        .with_state(state)
}

async fn require_admin_key(
    State(state): State<AdminState>,
    request: Request,
    next: Next,
) -> Response {
    if valid_bearer(request.headers(), &state.keys) {
        next.run(request).await
    } else {
        proxy_error_response(ProxyError::new(
            ErrorCode::UnauthenticatedError,
            "missing or unknown admin key",
        ))
    }
}

fn valid_bearer(headers: &HeaderMap, keys: &HashSet<String>) -> bool {
    let Some(value) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let token = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "));
    token.is_some_and(|token| keys.contains(token))
}

async fn handle_admin(
    State(state): State<AdminState>,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body> {
    let mut path = uri.path().to_owned();
    if let Some(query) = uri.query() {
        path.push('?');
        path.push_str(query);
    }
    let request = AdminRequest::new(path, pass_headers(&headers), body.to_vec());
    match AdminHandler::handle(&*state.service, request).await {
        Ok(response) => admin_http_response(&response),
        Err(error) => proxy_error_response(error),
    }
}

/// Carries non-credential metadata into the service contract. The bearer is
/// deliberately dropped after middleware authentication.
fn pass_headers(headers: &HeaderMap) -> Vec<DownstreamHeader> {
    headers
        .iter()
        .filter(|(name, _)| !name.as_str().eq_ignore_ascii_case("authorization"))
        .filter_map(|(name, value)| {
            value
                .to_str()
                .ok()
                .map(|v| DownstreamHeader::new(name.as_str().to_owned(), v.to_owned()))
        })
        .collect()
}

fn admin_http_response(response: &AdminResponse) -> Response<Body> {
    let status =
        StatusCode::from_u16(response.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    for header in response.headers() {
        if let (Ok(name), Ok(value)) = (
            header.name().parse::<axum::http::HeaderName>(),
            header.value().parse::<axum::http::HeaderValue>(),
        ) {
            builder = builder.header(name, value);
        }
    }
    builder
        .body(Body::from(response.body().to_vec()))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn proxy_error_response(error: ProxyError) -> Response<Body> {
    let status = match error.code() {
        ErrorCode::UnauthenticatedError => StatusCode::UNAUTHORIZED,
        ErrorCode::QuotaExceededError => StatusCode::TOO_MANY_REQUESTS,
        ErrorCode::PoolExhaustedError => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::UpstreamUnreachableError => StatusCode::BAD_GATEWAY,
        ErrorCode::ValidationError => StatusCode::BAD_REQUEST,
    };
    let body = serde_json::to_vec(&ErrorEnvelope::from_error(&error)).unwrap_or_else(|_| {
        b"{\"type\":\"error\",\"error\":{\"type\":\"Error\",\"message\":\"internal\"}}".to_vec()
    });
    (status, [("content-type", "application/json")], body).into_response()
}
