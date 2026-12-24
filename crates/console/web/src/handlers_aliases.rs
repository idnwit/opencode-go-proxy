//! Model-alias administration handlers: list, create, detail, target
//! mutations, and delete. Every route is admin-guarded like every `/admin`
//! route (`docs/specs/console/08-model-aliases.md`).

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

use ocp_console_usecases::{ConsoleError, ConsoleIdentity};

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::pages::admin_aliases::AliasDetailState;
use crate::routes::{
    Shared, authenticate, error_document, internal_error, is_htmx, redirect_or_hx, require_admin,
    respond,
};
use crate::shell;

use super::handlers::identity_clone;

#[derive(serde::Deserialize)]
pub(crate) struct AliasListQuery {
    create: Option<String>,
}

pub(crate) async fn admin_aliases<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<AliasListQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    if query.create.as_deref() == Some("1") {
        // The create modal lives on the list route: a `/new` child path would
        // shadow the valid alias id `new`.
        return Ok(Html(pages::admin_aliases::create_form(None, "", &[], false)).into_response());
    }
    let view = state
        .ops
        .aliases_view(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Model aliases",
        shell::Nav::AdminAliases,
        || pages::admin_aliases::render_list(&view),
    ))
}

#[derive(serde::Deserialize)]
pub(crate) struct CreateAliasForm {
    alias: String,
    #[serde(default)]
    confirm: Option<String>,
}

pub(crate) async fn create_alias<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Form(form): Form<CreateAliasForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let id = form.alias;
    // A provider-id alias can never resolve, so reject it up front instead of
    // offering the catalog-overlap confirmation flow.
    if state
        .ops
        .provider_definitions()
        .iter()
        .any(|definition| definition.id == id)
    {
        return Ok(Html(pages::admin_aliases::create_form(
            Some("Alias ids must not equal a registered provider id."),
            &id,
            &[],
            false,
        ))
        .into_response());
    }
    let shadowed = state
        .ops
        .alias_shadowed(identity_clone(&identity), id.clone())
        .await
        .map_err(|_| internal_error())?;
    let confirmed = form.confirm.as_deref() == Some(id.as_str());
    if !shadowed.is_empty() && !confirmed {
        let fragment = pages::admin_aliases::create_form(
            Some("Confirm the overlapping ids before creating this alias."),
            &id,
            &shadowed,
            true,
        );
        return Ok(Html(fragment).into_response());
    }
    match state
        .ops
        .create_alias(identity_clone(&identity), id.clone())
        .await
    {
        Ok(()) => Ok(redirect_or_hx(&headers, &format!("/admin/aliases/{}", crate::url_encode(&id)))),
        Err(ConsoleError::Conflict) => Ok(Html(pages::admin_aliases::create_form(
            Some("An alias with this id already exists."),
            &id,
            &shadowed,
            false,
        ))
        .into_response()),
        Err(ConsoleError::InvalidInput) => Ok(Html(pages::admin_aliases::create_form(
            Some(
                "Alias ids are 1–128 printable ASCII without whitespace or “/”, and must not equal a provider id.",
            ),
            &id,
            &shadowed,
            false,
        ))
        .into_response()),
        Err(_) => Err(internal_error()),
    }
}

pub(crate) async fn alias_detail<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    detail_response(
        &state,
        &headers,
        &identity,
        &id,
        AliasDetailState::default(),
    )
    .await
}

/// Re-renders the detail page with inline state, or maps absence to 404.
pub(super) async fn detail_response<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    identity: &ConsoleIdentity,
    id: &str,
    detail_state: AliasDetailState,
) -> Result<Response, Response> {
    match state
        .ops
        .alias_detail(identity_clone(identity), id.to_owned())
        .await
    {
        Ok(view) => Ok(respond(
            headers,
            identity,
            "Alias",
            shell::Nav::AdminAliases,
            || pages::admin_aliases::render_detail(&view, &detail_state),
        )),
        Err(ConsoleError::NotFound) => Ok(alias_not_found()),
        Err(_) => Err(internal_error()),
    }
}

pub(super) fn alias_not_found() -> Response {
    error_document(
        StatusCode::NOT_FOUND,
        "Alias not found",
        "That alias does not exist or was deleted.",
    )
}

fn parse_weight(raw: &str) -> Result<u32, &'static str> {
    raw.trim()
        .parse::<u32>()
        .map_err(|_| "Weight must be a whole number between 0 and 4294967295.")
}

pub(super) fn target_error_message(error: &ConsoleError) -> &'static str {
    match error {
        ConsoleError::Conflict => "That (provider, model) target is already on this alias.",
        ConsoleError::InvalidInput => {
            "Invalid target: the model must exist in the provider’s last-known catalog, and at least one target weight must stay positive."
        }
        ConsoleError::NotFound => "That target or alias no longer exists.",
        _ => "The target change could not be applied.",
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct TargetForm {
    provider: String,
    model: String,
    weight: String,
    /// An unchecked checkbox submits nothing, so absence means off.
    native_stop: Option<String>,
}

pub(crate) async fn add_alias_target<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<TargetForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let native_stop = form.native_stop.is_some();
    let weight = match parse_weight(&form.weight) {
        Ok(weight) => weight,
        Err(message) => {
            let detail_state = AliasDetailState {
                target_error: Some(message.to_owned()),
                provider: Some(form.provider),
                weight: form.weight,
                stop_emulated: !native_stop,
                ..Default::default()
            };
            return detail_response(&state, &headers, &identity, &id, detail_state).await;
        }
    };
    match state
        .ops
        .add_alias_target(
            identity_clone(&identity),
            id.clone(),
            form.provider.clone(),
            form.model.clone(),
            weight,
            native_stop,
        )
        .await
    {
        Ok(()) => Ok(redirect_or_hx(
            &headers,
            &format!("/admin/aliases/{}", crate::url_encode(&id)),
        )),
        Err(
            error @ (ConsoleError::Conflict | ConsoleError::InvalidInput | ConsoleError::NotFound),
        ) => {
            let detail_state = AliasDetailState {
                target_error: Some(target_error_message(&error).to_owned()),
                provider: Some(form.provider),
                weight: form.weight,
                stop_emulated: !native_stop,
                ..Default::default()
            };
            detail_response(&state, &headers, &identity, &id, detail_state).await
        }
        Err(_) => Err(internal_error()),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct WeightForm {
    provider: String,
    model: String,
    weight: String,
}

pub(crate) async fn set_alias_target_weight<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<WeightForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let weight = match parse_weight(&form.weight) {
        Ok(weight) => weight,
        Err(message) => {
            let detail_state = AliasDetailState {
                error: Some(message.to_owned()),
                ..Default::default()
            };
            return detail_response(&state, &headers, &identity, &id, detail_state).await;
        }
    };
    match state
        .ops
        .set_alias_target_weight(
            identity_clone(&identity),
            id.clone(),
            form.provider,
            form.model,
            weight,
        )
        .await
    {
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

#[derive(serde::Deserialize)]
pub(crate) struct TargetIdentityForm {
    provider: String,
    model: String,
}

pub(crate) async fn remove_alias_target<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<TargetIdentityForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    match state
        .ops
        .remove_alias_target(
            identity_clone(&identity),
            id.clone(),
            form.provider,
            form.model,
        )
        .await
    {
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

/// Re-renders the alias list page after a mutation.
async fn list_response<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    identity: &ConsoleIdentity,
) -> Result<Response, Response> {
    let view = state
        .ops
        .aliases_view(identity_clone(identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        headers,
        identity,
        "Model aliases",
        shell::Nav::AdminAliases,
        || pages::admin_aliases::render_list(&view),
    ))
}

/// Extracts the path of an absolute or origin-relative URL.
fn url_path(url: &str) -> &str {
    let base = url.split(['?', '#']).next().unwrap_or(url);
    if base.starts_with('/') {
        return base;
    }
    base.split_once("://")
        .and_then(|(_, rest)| rest.find('/').map(|start| &rest[start..]))
        .unwrap_or("/")
}

/// Returns whether an htmx request originated on an alias detail page.
/// Browsers send `HX-Current-URL` as an absolute URL.
fn on_alias_detail(headers: &HeaderMap) -> bool {
    headers
        .get("hx-current-url")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|url| url_path(url).starts_with("/admin/aliases/"))
}

#[derive(serde::Deserialize)]
pub(crate) struct EnabledForm {
    enabled: bool,
}

/// Flips the alias enabled flag, then re-renders the page the switch was
/// flipped on so the control and the stored state never disagree.
pub(crate) async fn set_alias_enabled<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<EnabledForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    match state
        .ops
        .set_alias_enabled(identity_clone(&identity), id.clone(), form.enabled)
        .await
    {
        Ok(()) if is_htmx(&headers) => {
            if on_alias_detail(&headers) {
                detail_response(
                    &state,
                    &headers,
                    &identity,
                    &id,
                    AliasDetailState::default(),
                )
                .await
            } else {
                list_response(&state, &headers, &identity).await
            }
        }
        Ok(()) => Ok(redirect_or_hx(
            &headers,
            &format!("/admin/aliases/{}", crate::url_encode(&id)),
        )),
        Err(ConsoleError::NotFound) => Ok(alias_not_found()),
        Err(_) => Err(internal_error()),
    }
}

pub(crate) async fn delete_alias<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    match state
        .ops
        .delete_alias(identity_clone(&identity), id.clone())
        .await
    {
        Ok(()) => Ok(redirect_or_hx(&headers, "/admin/aliases")),
        Err(ConsoleError::NotFound) => Ok(alias_not_found()),
        Err(ConsoleError::Conflict) => {
            let detail_state = AliasDetailState {
                error: Some(
                    "This alias changed since the page was rendered. Review the targets and delete again."
                        .to_owned(),
                ),
                ..Default::default()
            };
            detail_response(&state, &headers, &identity, &id, detail_state).await
        }
        Err(_) => Err(internal_error()),
    }
}
