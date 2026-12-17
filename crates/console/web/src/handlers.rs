//! Page handlers, one per console route.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

use ocp_console_usecases::{ConsoleIdentity, Period, RequestFilters};
use ocp_kernel_accounts::{DownstreamKeyId, TokenName};
use ocp_kernel_metering::UsageStatus;

use crate::components::dim_note;
use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{Shared, authenticate, internal_error, require_admin, respond};
use crate::shell;

#[derive(serde::Deserialize)]
pub(crate) struct PeriodQuery {
    period: Option<String>,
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
    Html(shell::sign_in_page(state.config.sign_in_url()))
}

pub(crate) async fn dashboard<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeriodQuery>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    state
        .ops
        .provision(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    let period = Period::parse(query.period.as_deref());
    let view = state
        .ops
        .dashboard(identity_clone(&identity), period)
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Dashboard",
        shell::Nav::Dashboard,
        || pages::dashboard::render(&view),
    ))
}

pub(crate) async fn tokens_page<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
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
    let name = TokenName::new(form.name.trim()).map_err(|_| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Html(dim_note("token names are 1–64 characters")),
        )
            .into_response()
    })?;
    let creation = state
        .ops
        .create_token(identity_clone(&identity), name)
        .await
        .map_err(|error| {
            let status = match error {
                ocp_console_usecases::ConsoleError::Conflict => StatusCode::CONFLICT,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (
                status,
                Html(dim_note("token limit reached or name already active")),
            )
                .into_response()
        })?;
    Ok(Html(pages::tokens::reveal(&creation)).into_response())
}

pub(crate) async fn revoke_token<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<StatusCode, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    state
        .ops
        .revoke_token(identity_clone(&identity), DownstreamKeyId::new(id))
        .await
        .map_err(|_| StatusCode::NOT_FOUND.into_response())?;
    Ok(StatusCode::OK)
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
    if query.cursor.is_some() && headers.contains_key("hx-request") {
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
    Ok(respond(
        &headers,
        &identity,
        "Requests",
        shell::Nav::Requests,
        || pages::requests::render(&page, &filters, &buckets),
    )
    .into_response())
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
) -> Result<Html<String>, Response> {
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
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert(
        axum::http::header::LOCATION,
        axum::http::HeaderValue::from_static("/sign-in"),
    );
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
