//! `/proxy/` HTTP surface: validate, usage report, pool sync.
//!
//! Every route requires the static bearer proxy service token
//! (`docs/specs/core/06-account-service.md` inter-service authentication).
//! These endpoints are never exposed to members or downstream clients.
//! Handlers are generic over the static operations port of `ops.rs`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, post};
use ocp_internal_api::{PoolSyncRequest, UsageReportRequest, UsageRollupRequest, ValidateRequest};

use crate::error::AccountError;
use crate::ops::AccountOperations;
use crate::token::ServiceToken;

/// Clock source type: injected unix-seconds time.
pub type ClockSource = Arc<dyn Fn() -> u64 + Send + Sync>;

/// State shared by every `/proxy/` handler.
struct ProxyState<A> {
    ops: Arc<A>,
}

/// Service-token middleware state, shared by the whole `/proxy/` surface.
struct ServiceAuth {
    token: ServiceToken,
}

/// Builds the `/proxy/` router guarded by the proxy service token.
pub fn proxy_router<A>(token: ServiceToken, ops: Arc<A>) -> Router
where
    A: AccountOperations + Send + Sync + 'static,
{
    let auth = Arc::new(ServiceAuth { token });
    Router::new()
        .route("/proxy/auth/validate", post(handle_validate::<A>))
        .route("/proxy/usage/report", post(handle_report::<A>))
        .route("/proxy/usage/rollup", post(handle_rollup::<A>))
        .route("/proxy/pool/sync", post(handle_sync::<A>))
        .with_state(Arc::new(ProxyState { ops }))
        .route_layer(middleware::from_fn_with_state(auth, require_service_token))
}

async fn require_service_token(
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

fn valid_service_bearer(headers: &HeaderMap, token: &ServiceToken) -> bool {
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
    State(state): State<Arc<ProxyState<A>>>,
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
    State(state): State<Arc<ProxyState<A>>>,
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

async fn handle_rollup<A>(
    State(state): State<Arc<ProxyState<A>>>,
    Json(request): Json<UsageRollupRequest>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    match state.ops.rollup(request).await {
        Ok(response) => Json(response).into_response(),
        Err(error) => storage_failure(&error),
    }
}

async fn handle_sync<A>(
    State(state): State<Arc<ProxyState<A>>>,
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
/// console-service-unreachable and rejects the downstream request — the
/// fail-closed rule of the spec.
fn storage_failure(error: &AccountError) -> Response {
    (
        StatusCode::SERVICE_UNAVAILABLE,
        Json(serde_json::json!({ "error": error.code() })),
    )
        .into_response()
}
