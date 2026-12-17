//! `/internal/` HTTP surface: validate, usage report, pool sync.
//!
//! Every route requires the static bearer service token
//! (`docs/specs/core/06-account-service.md` inter-service authentication).
//! These endpoints are never exposed to members or downstream clients.
//! Handlers are generic over the static operations port of `ops.rs`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, post};
use ocp_internal_api::{PoolSyncRequest, UsageReportRequest, ValidateRequest};

use crate::error::AccountError;
use crate::ops::AccountOperations;
use crate::token::ServiceToken;

/// Clock source type: injected unix-seconds time.
pub type ClockSource = Arc<dyn Fn() -> u64 + Send + Sync>;

/// State shared by every `/internal/` handler.
pub(crate) struct InternalState<A> {
    pub(crate) ops: Arc<A>,
}

/// Service-token middleware state, shared by the whole `/internal/` surface.
pub(crate) struct ServiceAuth {
    pub(crate) token: ServiceToken,
}

/// Builds the `/internal/` router.
///
/// Service-token authentication is applied by the composition root over the
/// merged `/internal/` surface (these endpoints plus the console endpoints);
/// this router carries endpoint logic only.
pub(crate) fn internal_router<A>(ops: Arc<A>) -> Router
where
    A: AccountOperations + Send + Sync + 'static,
{
    let state = Arc::new(InternalState { ops });
    Router::new()
        .route("/internal/auth/validate", post(handle_validate::<A>))
        .route("/internal/usage/report", post(handle_report::<A>))
        .route("/internal/pool/sync", post(handle_sync::<A>))
        .with_state(state)
}

pub(crate) async fn require_service_token(
    State(state): State<Arc<ServiceAuth>>,
    request: Request,
    next: Next,
) -> Response {
    if valid_service_bearer(request.headers(), &state.token) {
        next.run(request).await
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

pub(crate) fn valid_service_bearer(headers: &HeaderMap, token: &ServiceToken) -> bool {
    let Some(value) = headers.get("authorization").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    // The Bearer scheme is case-insensitive per RFC 9110 section 11.
    let presented = value
        .get(..7)
        .filter(|scheme| scheme.eq_ignore_ascii_case("bearer "))
        .map(|_| &value[7..]);
    presented.is_some_and(|presented| token.matches(presented))
}

async fn handle_validate<A>(
    State(state): State<Arc<InternalState<A>>>,
    Json(request): Json<ValidateRequest>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    match state.ops.validate(request).await {
        Ok(response) => Json(response).into_response(),
        Err(error) => storage_failure(&error),
    }
}

async fn handle_report<A>(
    State(state): State<Arc<InternalState<A>>>,
    Json(request): Json<UsageReportRequest>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    match state.ops.report(request).await {
        Ok(response) => Json(response).into_response(),
        Err(error) => storage_failure(&error),
    }
}

async fn handle_sync<A>(
    State(state): State<Arc<InternalState<A>>>,
    Json(request): Json<PoolSyncRequest>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    match state.ops.sync(request).await {
        Ok(response) => Json(response).into_response(),
        Err(error) => storage_failure(&error),
    }
}

/// Storage failures answer `503`: the proxy treats any validation failure as
/// account-service-unreachable and rejects the downstream request — the
/// fail-closed rule of the spec.
fn storage_failure(error: &AccountError) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({ "error": error.code() })),
    )
        .into_response()
}
