//! Dynamic add-target form fragment for model-alias administration.

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Uri};
use axum::response::{Html, Response};

use ocp_console_usecases::ConsoleError;

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{Shared, authenticate, internal_error, require_admin};

use super::handlers::identity_clone;
use super::handlers_aliases::alias_not_found;

#[derive(serde::Deserialize)]
pub(crate) struct ProviderQuery {
    provider: Option<String>,
}

/// Re-renders the add-target model/weight fields after a provider change.
pub(crate) async fn alias_target_form<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Query(query): Query<ProviderQuery>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let view = state
        .ops
        .alias_detail(identity_clone(&identity), id)
        .await
        .map_err(|error| match error {
            ConsoleError::NotFound => alias_not_found(),
            _ => internal_error(),
        })?;
    Ok(Html(pages::admin_aliases::target_fields_html(
        &view,
        query.provider.as_deref(),
        None,
        "50",
    )))
}
