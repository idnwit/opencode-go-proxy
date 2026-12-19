//! Downstream-token usage detail page handler (`GET /tokens/{id}`).

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use ocp_console_usecases::Period;
use ocp_kernel_accounts::DownstreamKeyId;

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{Shared, authenticate, internal_error, respond};
use crate::{handlers, shell};

/// Route path constant for the token usage detail page; the coordinator
/// wires it into `routes.rs` alongside the existing token mutations.
pub(crate) const TOKEN_USAGE_PATH: &str = "/tokens/{id}";

#[derive(serde::Deserialize)]
pub(crate) struct TokenUsageQuery {
    /// Period selector value (`24h`/`7d`/`30d`/`MTD`).
    pub period: Option<String>,
    /// Exact model filter.
    pub model: Option<String>,
}

/// Renders the owner-scoped token usage detail page.
///
/// A foreign or unknown token id is `404` rather than `403` so the endpoint
/// never confirms another member's token exists
/// (`docs/specs/console/04-usage-views.md` invariant).
pub(crate) async fn token_usage_page<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Query(query): Query<TokenUsageQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let period = Period::parse(query.period.as_deref());
    let model_filter = query.model.filter(|model| !model.is_empty());
    let token = DownstreamKeyId::new(id);
    let view = state
        .ops
        .token_usage(
            handlers::identity_clone(&identity),
            token,
            period,
            model_filter,
        )
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound
            | ocp_console_usecases::ConsoleError::Forbidden => {
                StatusCode::NOT_FOUND.into_response()
            }
            _ => internal_error(),
        })?;
    let title = format!("Token {}", view.token_name);
    let mut canonical = format!("/tokens/{}?period={}", view.token_id, period.as_str());
    if let Some(model) = &view.model_filter {
        canonical.push_str(&format!("&model={}", crate::url_encode(model)));
    }
    let mut response = respond(&headers, &identity, &title, shell::Nav::Tokens, || {
        pages::token_usage::render(&view)
    });
    // Period pills carry `hx-push-url` themselves; the model filter form is
    // a plain GET form, so the canonical URL arrives as a response header
    // for htmx-driven filter changes (`04-usage-views.md` rule 6).
    if crate::routes::is_htmx(&headers)
        && let Ok(value) = axum::http::HeaderValue::from_str(&canonical)
    {
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static("hx-push-url"),
            value,
        );
    }
    Ok(response)
}
