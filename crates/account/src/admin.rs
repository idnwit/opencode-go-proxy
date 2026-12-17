//! Machine-admin HTTP surface: `05-admin-api.md`, unchanged in shape and auth.
//!
//! The typed business logic is `ocp_edge_admin::AdminService`, reached through
//! the operations port; this module is the transport edge: static
//! machine-key bearer authentication in middleware, HTTP translated into
//! `AdminRequest`, and the non-streaming `AdminResponse` written back.
//! Machine keys only — never the inter-service token.
//!
//! Runtime-propagation note: in the three-service split the account service
//! holds no live key pool — pool changes propagate to the proxy within one
//! sync interval (`06-account-service.md` pool-sync rule 1). The admin service
//! is therefore wired with `NullPoolInspector`: storage remains the single
//! source of truth and sync is the only propagation channel, replacing the
//! single-process direct-runtime propagation.

use std::collections::HashSet;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, any};
use ocp_edge_api::{
    AdminRequest, AdminResponse, DownstreamHeader, ErrorCode, ErrorEnvelope, ProxyError,
};

use crate::ops::AccountOperations;
use ocp_internal_api::constant_time_eq;

/// Machine-admin router state: the operation service plus static bearer keys.
pub(crate) struct AdminState<A> {
    ops: Arc<A>,
    keys: HashSet<String>,
}

/// Builds the machine-admin router guarded by static bearer authentication.
pub(crate) fn admin_router<A>(ops: Arc<A>, keys: &[String]) -> Router
where
    A: AccountOperations + Send + Sync + 'static,
{
    let state = Arc::new(AdminState {
        ops,
        keys: keys.iter().cloned().collect(),
    });
    Router::new()
        .route("/admin/{*path}", any(handle_admin::<A>))
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            require_admin_key::<A>,
        ))
        .with_state(state)
}

async fn require_admin_key<A>(
    State(state): State<Arc<AdminState<A>>>,
    request: Request,
    next: Next,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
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
    // The Bearer scheme is case-insensitive per RFC 9110 section 11.
    let token = value
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("bearer "))
        .map(|_| &value[7..]);
    token.is_some_and(|token| {
        keys.iter()
            .any(|key| constant_time_eq(key.as_bytes(), token.as_bytes()))
    })
}

/// Maps the HTTP method onto the admin method vocabulary; anything outside
/// it is `Other` and rejected downstream with 405.
fn admin_method(method: &axum::http::Method) -> ocp_edge_api::AdminMethod {
    use ocp_edge_api::AdminMethod;
    match *method {
        axum::http::Method::GET => AdminMethod::Get,
        axum::http::Method::POST => AdminMethod::Post,
        axum::http::Method::PUT => AdminMethod::Put,
        axum::http::Method::DELETE => AdminMethod::Delete,
        _ => AdminMethod::Other,
    }
}

async fn handle_admin<A>(
    State(state): State<Arc<AdminState<A>>>,
    method: axum::http::Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response<Body>
where
    A: AccountOperations + Send + Sync + 'static,
{
    let mut path = uri.path().to_owned();
    if let Some(query) = uri.query() {
        path.push('?');
        path.push_str(query);
    }
    let request = AdminRequest::new(
        admin_method(&method),
        path,
        pass_headers(&headers),
        body.to_vec(),
    );
    match state.ops.admin(request).await {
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
        ErrorCode::AccountServiceUnreachableError => StatusCode::SERVICE_UNAVAILABLE,
        ErrorCode::UpstreamUnreachableError => StatusCode::BAD_GATEWAY,
        ErrorCode::ValidationError => StatusCode::BAD_REQUEST,
    };
    let body = serde_json::to_vec(&ErrorEnvelope::from_error(&error)).unwrap_or_else(|_| {
        b"{\"type\":\"error\",\"error\":{\"type\":\"Error\",\"message\":\"internal\"}}".to_vec()
    });
    (status, [("content-type", "application/json")], body).into_response()
}
