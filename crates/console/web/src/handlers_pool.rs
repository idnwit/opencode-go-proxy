//! Key-pool administration handlers: page, htmx live fragment, add-key modal
//! and mutation, enable/disable row mutations. Every route is admin-guarded
//! like every `/admin` route (`docs/specs/console/06-key-pool.md` rule 3).

use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

use ocp_console_usecases::ConsoleError;
use ocp_kernel_keypool::KeyId;

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{Shared, authenticate, internal_error, is_htmx, require_admin, respond};
use crate::shell;

use super::handlers::identity_clone;

pub(crate) async fn admin_pool<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let view = state
        .ops
        .pool_view(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Key pool",
        shell::Nav::AdminPool,
        || pages::admin_pool::render_page(&view, state.ops.now_unix()),
    ))
}

/// The `#pool-live` htmx poll fragment: KPI cards plus the table. Cooldown
/// countdowns are render-time values refreshed by the 30-second poll
/// (`docs/specs/console/06-key-pool.md` rule 6).
pub(crate) async fn admin_pool_live<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let view = state
        .ops
        .pool_view(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(Html(pages::admin_pool::live_html(
        &view,
        state.ops.now_unix(),
    )))
}

pub(crate) async fn add_key_form<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    Ok(Html(pages::admin_pool::add_key_dialog(None)))
}

#[derive(serde::Deserialize)]
pub(crate) struct AddKeyForm {
    key: String,
}

/// Adds one upstream key at runtime.
///
/// On success the response is the freshly rendered `#pool-live` fragment
/// itself, retargeted with `HX-Retarget`/`HX-Reswap` — server-side truth,
/// no client event dependency. The empty `#key-dialog` out-of-band swap
/// closes the modal in the same response. This replaces the earlier
/// `HX-Trigger: poolkeyschanged`-only design: htmx fires header-triggered
/// events on the swapping element, but that element (the form inside the
/// modal) is detached by the very swap that closes the dialog, so the
/// event can die before bubbling to the `from:body` listener. The header
/// still fires as a secondary signal for any future listener, but the
/// refresh no longer depends on it.
pub(crate) async fn add_key<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Form(form): Form<AddKeyForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    match state
        .ops
        .add_pool_key(identity_clone(&identity), form.key)
        .await
    {
        Ok(()) => {
            let view = state
                .ops
                .pool_view(identity_clone(&identity))
                .await
                .map_err(|_| internal_error())?;
            Ok(live_mutation_response(
                pages::admin_pool::mutation_response(&view, state.ops.now_unix()),
            ))
        }
        Err(ConsoleError::InvalidInput) => {
            let status = if is_htmx(&headers) {
                StatusCode::OK
            } else {
                StatusCode::UNPROCESSABLE_ENTITY
            };
            Ok((
                status,
                Html(pages::admin_pool::add_key_dialog(Some(
                    "Keys have the shape `oc_sk_` plus an alphanumeric body of at least 16 characters.",
                ))),
            )
                .into_response())
        }
        Err(ConsoleError::Conflict) => {
            let status = if is_htmx(&headers) {
                StatusCode::OK
            } else {
                StatusCode::CONFLICT
            };
            Ok((
                status,
                Html(pages::admin_pool::add_key_dialog(Some(
                    "This key is already in the pool.",
                ))),
            )
                .into_response())
        }
        Err(_) => Err(internal_error()),
    }
}

/// Wraps a mutation payload as the refreshed live fragment
/// (`docs/specs/console/06-key-pool.md` rule 6): htmx retargets the response
/// onto `#pool-live` and swaps it whole, so KPI counts and rows update
/// immediately rather than waiting for the 30-second poll.
fn live_mutation_response(body: String) -> Response {
    (
        StatusCode::OK,
        [
            ("hx-retarget", "#pool-live"),
            ("hx-reswap", "outerHTML"),
            ("hx-trigger", "poolkeyschanged"),
        ],
        Html(body),
    )
        .into_response()
}

async fn render_pool_mutation<B: ConsoleOperations>(
    state: &Shared<B>,
    identity: &ocp_console_usecases::ConsoleIdentity,
    result: Result<(), ConsoleError>,
) -> Result<Response, Response> {
    result.map_err(|error| match error {
        ConsoleError::NotFound => StatusCode::NOT_FOUND.into_response(),
        _ => internal_error(),
    })?;
    let view = state
        .ops
        .pool_view(identity_clone(identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(live_mutation_response(
        pages::admin_pool::mutation_response(&view, state.ops.now_unix()),
    ))
}

/// Applies enablement and returns the refreshed live fragment so KPI counts
/// and the mutated row update together.
async fn set_enabled<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    enabled: bool,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    require_admin(&identity)?;
    let result = state
        .ops
        .set_pool_key_enabled(identity_clone(&identity), KeyId::new(id), enabled)
        .await;
    render_pool_mutation(state, &identity, result).await
}

/// Applies free-models enablement and returns the refreshed live fragment.
async fn set_free_models_enabled<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    enabled: bool,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    require_admin(&identity)?;
    let result = state
        .ops
        .set_pool_key_free_models_enabled(identity_clone(&identity), KeyId::new(id), enabled)
        .await;
    render_pool_mutation(state, &identity, result).await
}

pub(crate) async fn disable_key<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_enabled(&state, &headers, &uri, id, false).await
}

pub(crate) async fn enable_key<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_enabled(&state, &headers, &uri, id, true).await
}

pub(crate) async fn disable_free_models<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_free_models_enabled(&state, &headers, &uri, id, false).await
}

pub(crate) async fn enable_free_models<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_free_models_enabled(&state, &headers, &uri, id, true).await
}

/// Applies request-body tracing enablement and returns the refreshed live fragment.
async fn set_trace_enabled<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    enabled: bool,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    require_admin(&identity)?;
    let result = state
        .ops
        .set_pool_key_trace_enabled(identity_clone(&identity), KeyId::new(id), enabled)
        .await;
    render_pool_mutation(state, &identity, result).await
}

pub(crate) async fn disable_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_trace_enabled(&state, &headers, &uri, id, false).await
}

pub(crate) async fn enable_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_trace_enabled(&state, &headers, &uri, id, true).await
}

pub(crate) async fn delete_key<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let result = state
        .ops
        .delete_pool_key(identity_clone(&identity), KeyId::new(id))
        .await;
    render_pool_mutation(&state, &identity, result).await
}
