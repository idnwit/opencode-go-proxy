//! Pool-key usage detail handler (`GET /admin/pool/keys/{id}`).
//!
//! Admin-guarded like every `/admin` route; unknown keys render the
//! conventional 404. The route constant is exported for the coordinator's
//! wiring in `routes.rs` (see the module report).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use ocp_console_usecases::{ConsoleError, Period};
use ocp_kernel_keypool::KeyId;

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{Shared, authenticate, internal_error, require_admin, respond};
use crate::shell;

use super::handlers::identity_clone;

/// Route path constant the coordinator mounts with `get(pool_key_detail)`.
///
/// The path deliberately matches the existing `DELETE /admin/pool/keys/{id}`
/// mutations: axum merges disjoint method sets on one path, so
/// `.route(POOL_KEY_USAGE_ROUTE, get(pool_key_detail::<B>))` composes with
/// the existing entries without conflict.
pub const POOL_KEY_USAGE_ROUTE: &str = "/admin/pool/keys/{id}";

#[derive(serde::Deserialize)]
pub(crate) struct PoolKeyQuery {
    period: Option<String>,
    model: Option<String>,
}

/// GET `/admin/pool/keys/{id}` — the pool-key usage detail screen.
pub(crate) async fn pool_key_detail<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Query(query): Query<PoolKeyQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let period = Period::parse(query.period.as_deref());
    let model = query.model.filter(|model| !model.is_empty());
    let result = state
        .ops
        .pool_key_usage(identity_clone(&identity), KeyId::new(id), period, model)
        .await;
    match result {
        Ok(view) => {
            let title = format!("Key {}", view.masked);
            Ok(respond(
                &headers,
                &identity,
                &title,
                shell::Nav::AdminPool,
                || pages::pool_key_detail::render(&view),
            ))
        }
        Err(ConsoleError::NotFound) => Err(crate::routes::error_document(
            StatusCode::NOT_FOUND,
            "Key not found",
            "No upstream pool key exists with this id.",
        )),
        Err(ConsoleError::Forbidden) => Err(StatusCode::FORBIDDEN.into_response()),
        Err(_) => Err(internal_error()),
    }
}
