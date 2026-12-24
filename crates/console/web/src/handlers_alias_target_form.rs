//! Dynamic add-target form fragment and the per-target native-stop switch for
//! model-alias administration.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, Uri};
use axum::response::{Html, Response};

use ocp_console_usecases::ConsoleError;

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::pages::admin_aliases::AliasDetailState;
use crate::routes::{Shared, authenticate, internal_error, redirect_or_hx, require_admin};

use super::handlers::identity_clone;
use super::handlers_aliases::{alias_not_found, detail_response, target_error_message};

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
        true,
    )))
}

#[derive(serde::Deserialize)]
pub(crate) struct NativeStopForm {
    provider: String,
    model: String,
    native_stop: bool,
}

/// Sets one target's native-stop flag from its table switch.
pub(crate) async fn set_alias_target_native_stop<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<NativeStopForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let result = state
        .ops
        .set_alias_target_native_stop(
            identity_clone(&identity),
            id.clone(),
            form.provider,
            form.model,
            form.native_stop,
        )
        .await;
    match result {
        Ok(()) => Ok(redirect_or_hx(
            &headers,
            &format!("/admin/aliases/{}", crate::url_encode(&id)),
        )),
        Err(
            error @ (ConsoleError::Conflict | ConsoleError::InvalidInput | ConsoleError::NotFound),
        ) => {
            let detail_state = AliasDetailState {
                error: Some(target_error_message(&error).to_owned()),
                ..Default::default()
            };
            detail_response(&state, &headers, &identity, &id, detail_state).await
        }
        Err(_) => Err(internal_error()),
    }
}
