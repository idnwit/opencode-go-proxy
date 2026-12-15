//! Page handlers, one per console route.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

use ocp_console_usecases::{ConsoleIdentity, Period, RequestFilters};
use ocp_kernel_accounts::{DownstreamKeyId, Role, TokenName, UserId};
use ocp_kernel_metering::UsageStatus;
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};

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
}

fn parse_filters(query: &HistoryQuery) -> RequestFilters {
    let status = match query.status.as_deref() {
        Some("200") => Some(UsageStatus::Completed),
        Some("incomplete") => Some(UsageStatus::Incomplete),
        Some("500") => Some(UsageStatus::Failed),
        _ => None,
    };
    RequestFilters {
        model: query.model.clone().filter(|m| !m.is_empty()),
        status,
        token: query.token.clone().filter(|t| !t.is_empty()),
        from_ms: None,
        to_ms: None,
    }
}

/// Copies identity fields for move-into-closure use.
pub(crate) fn identity_clone(identity: &ConsoleIdentity) -> ConsoleIdentity {
    ConsoleIdentity::new(
        identity.user_id().clone(),
        identity.role(),
        identity.session_id().to_owned(),
    )
}

pub(crate) async fn sign_in_page(State(state): State<Shared>) -> Html<String> {
    Html(shell::sign_in_page(state.config.sign_in_url()))
}

pub(crate) async fn dashboard(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeriodQuery>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    (state.ops.provision)(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    let period = Period::parse(query.period.as_deref());
    let view = (state.ops.dashboard)((identity_clone(&identity), period))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Dashboard",
        shell::Nav::Dashboard,
        pages::dashboard::render(&view),
    ))
}

pub(crate) async fn tokens_page(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let rows = (state.ops.list_tokens)(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Tokens",
        shell::Nav::Tokens,
        pages::tokens::render(&rows),
    ))
}

pub(crate) async fn token_form(
    State(state): State<Shared>,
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

pub(crate) async fn create_token(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Form(form): Form<TokenForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let name = TokenName::new(form.name.trim()).map_err(|_| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Html("<p class=\"dim\">token names are 1–64 characters</p>".to_owned()),
        )
            .into_response()
    })?;
    let creation = (state.ops.create_token)((identity_clone(&identity), name))
        .await
        .map_err(|error| {
            let status = match error {
                ocp_console_usecases::ConsoleError::Conflict => StatusCode::CONFLICT,
                _ => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (
                status,
                Html("<p class=\"dim\">token limit reached or name already active</p>".to_owned()),
            )
                .into_response()
        })?;
    Ok(Html(pages::tokens::reveal(&creation)).into_response())
}

pub(crate) async fn revoke_token(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<StatusCode, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    (state.ops.revoke_token)((identity_clone(&identity), DownstreamKeyId::new(id)))
        .await
        .map_err(|_| StatusCode::NOT_FOUND.into_response())?;
    Ok(StatusCode::OK)
}

pub(crate) async fn requests_page(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<HistoryQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let filters = parse_filters(&query);
    let page = (state.ops.history)((
        identity_clone(&identity),
        filters.clone(),
        query.cursor.clone(),
        25,
    ))
    .await
    .map_err(|_| internal_error())?;
    if query.cursor.is_some() && headers.contains_key("hx-request") {
        let rows: String = page.rows.iter().map(pages::requests::row_html).collect();
        return Ok(Html(rows).into_response());
    }
    let mut buckets = [0u64; 60];
    let now_ms = (state.ops.now_unix)() * 1_000;
    for row in &page.rows {
        let age = now_ms.saturating_sub(row.timestamp_ms);
        let bucket = (age / 60_000).min(59) as usize;
        buckets[59 - bucket] = buckets[59 - bucket].saturating_add(1);
    }
    let main = pages::requests::render(&page, &filters, &buckets);
    Ok(respond(&headers, &identity, "Requests", shell::Nav::Requests, main).into_response())
}

pub(crate) async fn request_drawer(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    let page = (state.ops.history)((
        identity_clone(&identity),
        RequestFilters::default(),
        None,
        200,
    ))
    .await
    .map_err(|_| internal_error())?;
    let row = page
        .rows
        .iter()
        .find(|row| row.id == id)
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
    Ok(Html(pages::requests::drawer(row)))
}

pub(crate) async fn admin_usage(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Query(query): Query<PeriodQuery>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let period = Period::parse(query.period.as_deref());
    let view = (state.ops.fleet)((identity_clone(&identity), period))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Fleet usage",
        shell::Nav::AdminUsage,
        pages::admin_usage::render(&view, period),
    ))
}

pub(crate) async fn admin_members(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let rows = (state.ops.members_list)(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Members",
        shell::Nav::AdminMembers,
        pages::admin_members::render_list(&rows),
    ))
}

pub(crate) async fn admin_member_detail(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    let view = (state.ops.member_detail)((identity_clone(&identity), user.clone()))
        .await
        .map_err(|_| internal_error())?;
    let as_member = ConsoleIdentity::new(user, Role::Member, identity.session_id().to_owned());
    let recent = (state.ops.history)((as_member, RequestFilters::default(), None, 10))
        .await
        .map(|page| page.rows)
        .unwrap_or_default();
    let main = pages::admin_members::render_detail(&view, &recent, (state.ops.now_unix)());
    Ok(respond(
        &headers,
        &identity,
        "Member",
        shell::Nav::AdminMembers,
        main,
    ))
}

#[derive(serde::Deserialize)]
pub(crate) struct QuotaForm {
    tokens_total: Option<String>,
    cost_total_dollars: Option<String>,
}

pub(crate) async fn edit_quota(
    State(state): State<Shared>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<QuotaForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    let mut dimensions = std::collections::BTreeMap::new();
    if let Some(tokens) = form
        .tokens_total
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let amount: u64 = tokens.parse().map_err(|_| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                "tokens must be a whole number",
            )
                .into_response()
        })?;
        dimensions.insert(Dimension::TokensTotal, QuotaBound::Finite(amount));
    }
    if let Some(dollars) = form
        .cost_total_dollars
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        let parsed: f64 = dollars.parse().map_err(|_| {
            (
                StatusCode::UNPROCESSABLE_ENTITY,
                "cost must be a dollar amount",
            )
                .into_response()
        })?;
        if !(parsed.is_finite() && parsed >= 0.0) {
            return Err((StatusCode::UNPROCESSABLE_ENTITY, "cost must be positive").into_response());
        }
        #[allow(
            clippy::cast_sign_loss,
            clippy::cast_possible_truncation,
            reason = "sign and magnitude validated above; micro-USD fits u64 for any sane budget"
        )]
        let micro = (parsed * 1_000_000.0).round() as u64;
        dimensions.insert(Dimension::CostTotal, QuotaBound::Finite(micro));
    }
    let policy = if dimensions.is_empty() {
        None
    } else {
        Some(QuotaPolicy::from_dimensions(dimensions))
    };
    (state.ops.set_private_policy)((identity_clone(&identity), user.clone(), policy))
        .await
        .map_err(|_| internal_error())?;
    let view = (state.ops.member_detail)((identity_clone(&identity), user))
        .await
        .map_err(|_| internal_error())?;
    let main = pages::admin_members::render_detail(&view, &[], (state.ops.now_unix)());
    Ok(respond(
        &headers,
        &identity,
        "Member",
        shell::Nav::AdminMembers,
        main,
    )
    .into_response())
}

pub(crate) async fn logout(State(state): State<Shared>, headers: HeaderMap, uri: Uri) -> Response {
    if let Ok(identity) = authenticate(&state, &headers, &uri).await {
        // Best-effort backend revocation; failure still clears the cookie
        // because token lifetime is bounded to ~60 seconds regardless.
        let _ = (state.ops.revoke_session)(identity.session_id().to_owned()).await;
    }
    (
        StatusCode::SEE_OTHER,
        [
            (axum::http::header::LOCATION, "/sign-in".to_owned()),
            (
                axum::http::header::SET_COOKIE,
                "__session=; Path=/; Max-Age=0; HttpOnly".to_owned(),
            ),
        ],
    )
        .into_response()
}
