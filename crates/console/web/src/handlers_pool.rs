//! Key-pool administration handlers: page, htmx live fragment, add-key modal
//! and mutation, enable/disable row mutations. Every route is admin-guarded
//! like every `/admin` route (`docs/specs/console/06-key-pool.md` rule 3).

use axum::extract::{Form, Path, Query, State};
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
    Query(query): Query<std::collections::HashMap<String, String>>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    Ok(Html(provider_dialog(
        &state,
        query.get("provider").map(String::as_str),
        None,
    )))
}

#[derive(serde::Deserialize)]
pub(crate) struct AddKeyForm {
    key: String,
    provider: Option<String>,
    #[serde(flatten)]
    fields: std::collections::HashMap<String, String>,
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
    let selected = form.provider.clone();
    let result = submit_key(&state, identity_clone(&identity), form).await;
    match result {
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
                Html(provider_dialog(&state, selected.as_deref(), Some(if selected.is_none() {
                    "Keys have the shape `oc_sk_` plus an alphanumeric body of at least 16 characters."
                } else {
                    "Invalid credential or provider configuration. Check the selected provider and config fields."
                }))),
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
                Html(provider_dialog(
                    &state,
                    selected.as_deref(),
                    Some("This key is already in the pool."),
                )),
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

fn provider_dialog<B: ConsoleOperations>(
    state: &Shared<B>,
    selected: Option<&str>,
    error: Option<&str>,
) -> String {
    let definitions = state.ops.provider_definitions();
    if definitions.is_empty() {
        return pages::admin_pool::add_key_dialog(error);
    }
    pages::admin_pool::provider_key_dialog(&definitions, selected, error)
}

fn form_config(
    definitions: &[ocp_upstream_contract::ProviderDefinition],
    provider: &str,
    fields: &std::collections::HashMap<String, String>,
) -> Result<String, ()> {
    let definition = definitions
        .iter()
        .find(|definition| definition.id == provider)
        .ok_or(())?;
    let schema: serde_json::Value =
        serde_json::from_str(&definition.schema_json).map_err(|_| ())?;
    let properties = schema["properties"].as_object().ok_or(())?;
    let mut config = serde_json::Map::new();
    for (name, value) in fields {
        let field = name.strip_prefix("config.").ok_or(())?;
        let property = properties.get(field).ok_or(())?;
        if value.trim().is_empty() {
            continue;
        }
        let value = match property["type"].as_str() {
            Some("object") => serde_json::from_str(value).map_err(|_| ())?,
            Some("string") => serde_json::Value::String(value.trim().to_owned()),
            _ => return Err(()),
        };
        config.insert(field.to_owned(), value);
    }
    Ok(serde_json::Value::Object(config).to_string())
}

async fn submit_key<B: ConsoleOperations>(
    state: &Shared<B>,
    identity: ocp_console_usecases::ConsoleIdentity,
    form: AddKeyForm,
) -> Result<(), ConsoleError> {
    let Some(provider) = form.provider else {
        return state.ops.add_pool_key(identity, form.key).await;
    };
    let config = form_config(&state.ops.provider_definitions(), &provider, &form.fields)
        .map_err(|_| ConsoleError::InvalidInput)?;
    state
        .ops
        .add_provider_key(identity, form.key, provider, config)
        .await
}

#[cfg(test)]
mod provider_tests {
    use super::*;

    #[test]
    fn form_values_are_validated_against_provider_schema() {
        let definitions = vec![ocp_upstream_contract::ProviderDefinition {
            id: "cloud".into(),
            name: "Cloud".into(),
            stream_usage_injection: false,
            supports_balance: true,
            schema_json:
                r#"{"properties":{"base_url":{"type":"string"},"prices":{"type":"object"}}}"#.into(),
        }];
        let fields = std::collections::HashMap::from([
            ("config.base_url".into(), "https://example.com".into()),
            ("config.prices".into(), "{}".into()),
        ]);
        let config: serde_json::Value =
            serde_json::from_str(&form_config(&definitions, "cloud", &fields).unwrap()).unwrap();
        assert_eq!(config["base_url"], "https://example.com");
        assert!(config["prices"].is_object());
        assert!(form_config(&definitions, "unknown", &fields).is_err());
        let fields = std::collections::HashMap::from([("config.unrecognized".into(), "x".into())]);
        assert!(form_config(&definitions, "cloud", &fields).is_err());
    }
}
