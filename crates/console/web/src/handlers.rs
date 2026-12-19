//! Page handlers, one per console route.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

use ocp_console_usecases::{ConsoleIdentity, Period, RequestFilters};
use ocp_kernel_accounts::{DownstreamKeyId, TokenName};
use ocp_kernel_metering::UsageStatus;

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{
    Shared, authenticate, fragment_or_error, internal_error, is_htmx, redirect_or_hx,
    require_admin, respond,
};
use crate::shell;

#[derive(serde::Deserialize)]
pub(crate) struct PeriodQuery {
    pub(crate) period: Option<String>,
    pub(crate) model: Option<String>,
}

/// Parses the optional exact-model filter shared by usage screens.
pub(crate) fn model_filter(query_model: Option<String>) -> Option<String> {
    query_model.filter(|model| !model.is_empty())
}

#[derive(serde::Deserialize)]
pub(crate) struct HistoryQuery {
    cursor: Option<String>,
    model: Option<String>,
    status: Option<String>,
    token: Option<String>,
    from: Option<String>,
    to: Option<String>,
}

/// Parses one date-range endpoint: `YYYY-MM-DD` from the date input, or raw
/// unix ms for the load-more links that round-trip exact window bounds.
fn parse_bound(value: Option<&String>) -> Option<u64> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    if value.contains('-') {
        return crate::fmt::parse_date_ms(value);
    }
    value.parse::<u64>().ok()
}

fn parse_filters(query: &HistoryQuery) -> RequestFilters {
    let status = match query.status.as_deref() {
        Some("200") => Some(UsageStatus::Completed),
        Some("incomplete") => Some(UsageStatus::Incomplete),
        Some("500") => Some(UsageStatus::Failed),
        _ => None,
    };
    // `to` is inclusive of the picked day: the filter comparison is
    // exclusive, so a parsed `YYYY-MM-DD` midnight advances by one day. Raw
    // unix-ms values round-trip exact window bounds unchanged.
    let to_ms = match query.to.as_deref().map(str::trim) {
        Some(value) if value.contains('-') => {
            crate::fmt::parse_date_ms(value).map(|ms| ms.saturating_add(86_400_000))
        }
        Some(value) if !value.is_empty() => value.parse::<u64>().ok(),
        _ => None,
    };
    RequestFilters {
        model: query.model.clone().filter(|m| !m.is_empty()),
        status,
        token: query.token.clone().filter(|t| !t.is_empty()),
        from_ms: parse_bound(query.from.as_ref()),
        to_ms,
        // The member history surface never filters by upstream key; the
        // filter exists for admin drill-downs (`04-usage-views.md`).
        upstream_key: None,
    }
}

/// Copies identity fields for move-into-closure use.
pub(crate) fn identity_clone(identity: &ConsoleIdentity) -> ConsoleIdentity {
    ConsoleIdentity::new(
        identity.user_id().clone(),
        identity.role(),
        identity.session_id().to_owned(),
    )
    .with_email(identity.email().map(str::to_owned))
    .with_org_role(identity.org_role().map(str::to_owned))
}

pub(crate) async fn sign_in_page<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
) -> Html<String> {
    Html(shell::sign_in_page(
        state.config.sign_in_url(),
        state.config.dev_auth(),
    ))
}

pub(crate) async fn dashboard<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeriodQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let period = Period::parse(query.period.as_deref());
    let view = state
        .ops
        .dashboard(identity_clone(&identity), period, model_filter(query.model))
        .await
        .map_err(|_| internal_error())?;
    let mut response = respond(
        &headers,
        &identity,
        "Dashboard",
        shell::Nav::Dashboard,
        || pages::dashboard::render(&view),
    );
    push_canonical_usage_url(
        &headers,
        &mut response,
        "/",
        period,
        view.model_filter.as_deref(),
    );
    Ok(response)
}

/// Pushes the canonical period+model URL for htmx-driven filter changes so
/// the shared anatomy stays shareable (`04-usage-views.md` rule 6); period
/// pills carry their own `hx-push-url`, but the filter form does not.
pub(crate) fn push_canonical_usage_url(
    headers: &HeaderMap,
    response: &mut Response,
    base: &str,
    period: ocp_console_usecases::Period,
    model: Option<&str>,
) {
    if !is_htmx(headers) {
        return;
    }
    let mut canonical = format!("{base}?period={}", period.as_str());
    if let Some(model) = model {
        canonical.push_str(&format!("&model={}", crate::url_encode(model)));
    }
    if let Ok(value) = axum::http::HeaderValue::from_str(&canonical) {
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static("hx-push-url"),
            value,
        );
    }
}

pub(crate) async fn tokens_page<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let rows = state
        .ops
        .list_tokens(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Tokens",
        shell::Nav::Tokens,
        || pages::tokens::render(&rows),
    ))
}

pub(crate) async fn token_form<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
    let _identity = authenticate(&state, &headers, &uri).await?;
    Ok(Html(pages::tokens::create_form()))
}

#[derive(serde::Deserialize)]
pub(crate) struct TokenForm {
    name: String,
}

pub(crate) async fn create_token<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Form(form): Form<TokenForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let submitted = form.name.trim().to_owned();
    let name = match TokenName::new(&submitted) {
        Ok(name) => name,
        Err(_) => {
            const MESSAGE: &str = "Token names are 1–64 characters.";
            let fragment = pages::tokens::create_form_with_error(Some(MESSAGE), &submitted);
            return Ok(fragment_or_error(
                &headers,
                StatusCode::UNPROCESSABLE_ENTITY,
                fragment,
                "Token not created",
                MESSAGE,
            ));
        }
    };
    let creation = match state
        .ops
        .create_token(identity_clone(&identity), name)
        .await
    {
        Ok(creation) => creation,
        Err(ocp_console_usecases::ConsoleError::Conflict) => {
            const MESSAGE: &str = "That name is already used by an active token, or you reached the 20 active token limit.";
            let fragment = pages::tokens::create_form_with_error(Some(MESSAGE), &submitted);
            return Ok(fragment_or_error(
                &headers,
                StatusCode::CONFLICT,
                fragment,
                "Token not created",
                MESSAGE,
            ));
        }
        Err(_) => return Err(internal_error()),
    };
    let rows = state
        .ops
        .list_tokens(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(Html(pages::tokens::creation_response(&creation, &rows)).into_response())
}

pub(crate) async fn revoke_token<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let token_id = DownstreamKeyId::new(id);
    state
        .ops
        .revoke_token(identity_clone(&identity), token_id.clone())
        .await
        .map_err(|_| StatusCode::NOT_FOUND.into_response())?;
    let rows = state
        .ops
        .list_tokens(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    let row = rows
        .iter()
        .find(|row| row.id == token_id)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
    Ok(Html(pages::tokens::row_html(row)).into_response())
}

pub(crate) async fn regenerate_token<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let token_id = DownstreamKeyId::new(id);
    let creation = state
        .ops
        .regenerate_token(identity_clone(&identity), token_id)
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound => StatusCode::NOT_FOUND.into_response(),
            ocp_console_usecases::ConsoleError::Conflict => StatusCode::CONFLICT.into_response(),
            _ => internal_error(),
        })?;
    let rows = state
        .ops
        .list_tokens(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(Html(pages::tokens::creation_response(&creation, &rows)).into_response())
}

async fn set_token_trace<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    enabled: bool,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    let token_id = DownstreamKeyId::new(id);
    state
        .ops
        .set_token_trace_enabled(identity_clone(&identity), token_id, enabled)
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound => StatusCode::NOT_FOUND.into_response(),
            _ => internal_error(),
        })?;
    if !is_htmx(headers) {
        return Ok(redirect_or_hx(headers, "/tokens"));
    }
    let rows = state
        .ops
        .list_tokens(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(Html(pages::tokens::panel_html(&rows)).into_response())
}

pub(crate) async fn enable_token_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_token_trace(&state, &headers, &uri, id, true).await
}

pub(crate) async fn disable_token_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_token_trace(&state, &headers, &uri, id, false).await
}

/// Renders the static integration guide
/// (`docs/specs/console/07-integration-guide.md`): no member data beyond the
/// display-only edge URL interpolation.
pub(crate) async fn how_to_use_page<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let (edge, configured) = match state.config.edge_public_url() {
        Some(url) => (url.to_owned(), true),
        None => ("<edge-url>".to_owned(), false),
    };
    Ok(respond(
        &headers,
        &identity,
        "How to use",
        shell::Nav::HowToUse,
        move || pages::how_to_use::render(&edge, configured),
    ))
}

pub(crate) async fn requests_page<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<HistoryQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let filters = parse_filters(&query);
    let page = state
        .ops
        .history(
            identity_clone(&identity),
            filters.clone(),
            query.cursor.clone(),
            25,
        )
        .await
        .map_err(|_| internal_error())?;
    if query.cursor.is_some() && is_htmx(&headers) {
        let rows: String = page.rows.iter().map(pages::requests::row_html).collect();
        return Ok(Html(rows).into_response());
    }
    let mut buckets = [0u64; 60];
    let now_ms = state.ops.now_unix() * 1_000;
    for row in &page.rows {
        let age = now_ms.saturating_sub(row.timestamp_ms);
        let bucket = (age / 60_000).min(59) as usize;
        buckets[59 - bucket] = buckets[59 - bucket].saturating_add(1);
    }
    let mut response = respond(
        &headers,
        &identity,
        "Requests",
        shell::Nav::Requests,
        || pages::requests::render(&page, &filters, &buckets),
    );
    if is_htmx(&headers)
        && let Ok(value) =
            axum::http::HeaderValue::from_str(&pages::requests::canonical_url(&filters))
    {
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static("hx-push-url"),
            value,
        );
    }
    Ok(response)
}

pub(crate) async fn request_drawer<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let page = state
        .ops
        .history(
            identity_clone(&identity),
            RequestFilters::default(),
            None,
            200,
        )
        .await
        .map_err(|_| internal_error())?;
    let row = page
        .rows
        .iter()
        .find(|row| row.id == id)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
    Ok(Html(pages::requests::drawer(row)))
}

pub(crate) async fn admin_usage<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeriodQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let period = Period::parse(query.period.as_deref());
    let view = state
        .ops
        .fleet(identity_clone(&identity), period)
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Fleet usage",
        shell::Nav::AdminUsage,
        || pages::admin_usage::render(&view, period),
    ))
}

/// Clerk cookie names the console clears on sign-out.
///
/// `docs/specs/console/01-identity.md` sign-out rule 1 names `__session`;
/// the client-state cookies are cleared alongside it so a later handshake
/// cannot resurrect stale Clerk state.
const CLERK_COOKIES: [&str; 3] = ["__session", "__client_uat", "__clerk_db_jwt"];

pub(crate) async fn logout<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Ok(identity) = authenticate(&state, &headers, &uri).await {
        // Best-effort backend revocation; failure still clears the cookie
        // because token lifetime is bounded to ~60 seconds regardless.
        let _ = state
            .ops
            .revoke_session(identity.session_id().to_owned())
            .await;
    }
    let mut response = redirect_or_hx(&headers, "/sign-in");
    for name in CLERK_COOKIES {
        let value = format!("{name}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax");
        if let Ok(value) = axum::http::HeaderValue::from_str(&value) {
            response
                .headers_mut()
                .append(axum::http::header::SET_COOKIE, value);
        }
    }
    response
}
