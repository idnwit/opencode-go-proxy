//! Team administration handlers.

use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Redirect, Response};

use ocp_kernel_accounts::{TeamId, UserId};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{Shared, authenticate, internal_error, require_admin, respond};
use crate::shell;

use super::handlers::identity_clone;

pub(crate) async fn admin_teams<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let rows = state
        .ops
        .teams_list(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Teams",
        shell::Nav::AdminTeams,
        || pages::admin_teams::render_list(&rows),
    ))
}

pub(crate) async fn team_form<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    Ok(Html(pages::admin_teams::create_form()))
}

#[derive(serde::Deserialize)]
pub(crate) struct TeamForm {
    name: String,
    tokens_total: Option<String>,
}

pub(crate) async fn create_team<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Form(form): Form<TeamForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let mut dimensions = std::collections::BTreeMap::new();
    if let Some(tokens) = form
        .tokens_total
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        && let Ok(amount) = tokens.parse::<u64>()
    {
        dimensions.insert(Dimension::TokensTotal, QuotaBound::Finite(amount));
    }
    state
        .ops
        .create_team(
            identity_clone(&identity),
            form.name,
            QuotaPolicy::from_dimensions(dimensions),
        )
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::Conflict => {
                (StatusCode::CONFLICT, "a team with this name already exists").into_response()
            }
            ocp_console_usecases::ConsoleError::InvalidInput => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "team names are 1–64 characters",
            )
                .into_response(),
            _ => internal_error(),
        })?;
    Ok(Redirect::to("/admin/teams").into_response())
}

pub(crate) async fn admin_team_detail<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let view = state
        .ops
        .team_detail(identity_clone(&identity), TeamId::new(&id))
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(|| StatusCode::NOT_FOUND.into_response())?;
    Ok(respond(
        &headers,
        &identity,
        "Team",
        shell::Nav::AdminTeams,
        || pages::admin_teams::render_detail(&view),
    ))
}

#[derive(serde::Deserialize)]
pub(crate) struct MemberForm {
    user_id: String,
}

pub(crate) async fn add_member<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<MemberForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    state
        .ops
        .add_member(
            identity_clone(&identity),
            TeamId::new(&id),
            UserId::new(form.user_id.trim()),
        )
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "unknown member or team — members appear after their first sign-in",
            )
                .into_response(),
            _ => internal_error(),
        })?;
    Ok(Redirect::to(&format!("/admin/teams/{id}")).into_response())
}

pub(crate) async fn remove_member<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path((id, user)): Path<(String, String)>,
) -> Result<StatusCode, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    state
        .ops
        .remove_member(
            identity_clone(&identity),
            TeamId::new(id),
            UserId::new(user),
        )
        .await
        .map_err(|_| StatusCode::NOT_FOUND.into_response())?;
    Ok(StatusCode::OK)
}
