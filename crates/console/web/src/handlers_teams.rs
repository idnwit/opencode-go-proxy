//! Team administration handlers.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

use ocp_kernel_accounts::{TeamId, UserId};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};

use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{
    Shared, authenticate, error_document, fragment_or_error, internal_error, is_htmx,
    redirect_or_hx, require_admin, respond,
};
use crate::shell;

use super::handlers::identity_clone;

/// Parses the shared dollar/token cap form fields into a quota policy.
///
/// Both fields are optional: blank leaves that dimension absent from the
/// policy, and both blank yields an empty policy. Non-empty invalid values are
/// rejected with a user-facing message rather than silently creating an
/// unlimited or partial policy.
pub(crate) fn policy_from_fields(
    tokens_total: Option<&str>,
    cost_total_dollars: Option<&str>,
) -> Result<QuotaPolicy, &'static str> {
    let mut dimensions = std::collections::BTreeMap::new();
    if let Some(tokens) = tokens_total
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let amount: u64 = tokens
            .parse()
            .map_err(|_| "Token cap must be a whole number, for example 12000000.")?;
        dimensions.insert(Dimension::TokensTotal, QuotaBound::Finite(amount));
    }
    if let Some(dollars) = cost_total_dollars
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let parsed: f64 = dollars
            .parse()
            .map_err(|_| "Cost cap must be a dollar amount, for example 50.")?;
        if !(parsed.is_finite() && parsed >= 0.0) {
            return Err("Cost cap must be a positive dollar amount.");
        }
        if parsed > 18_446_744_073.0 {
            return Err("Cost cap is too large.");
        }
        #[allow(
            clippy::cast_sign_loss,
            clippy::cast_possible_truncation,
            reason = "sign and magnitude validated above; micro-USD fits u64 for any sane budget"
        )]
        let micro = (parsed * 1_000_000.0).round() as u64;
        dimensions.insert(Dimension::CostTotal, QuotaBound::Finite(micro));
    }
    Ok(QuotaPolicy::from_dimensions(dimensions))
}

pub(crate) async fn admin_teams<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, Response> {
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
    cost_total_dollars: Option<String>,
}

pub(crate) async fn create_team<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Form(form): Form<TeamForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let name = form.name.trim().to_owned();
    let cost = form.cost_total_dollars.unwrap_or_default();
    let tokens = form.tokens_total.unwrap_or_default();
    let policy = match policy_from_fields(Some(&tokens), Some(&cost)) {
        Ok(policy) => policy,
        Err(message) => {
            let fragment =
                pages::admin_teams::create_form_with_error(Some(message), &name, &cost, &tokens);
            return Ok(fragment_or_error(
                &headers,
                StatusCode::UNPROCESSABLE_ENTITY,
                fragment,
                "Team not created",
                message,
            ));
        }
    };
    match state
        .ops
        .create_team(identity_clone(&identity), name.clone(), policy)
        .await
    {
        Ok(_) => Ok(redirect_or_hx(&headers, "/admin/teams")),
        Err(ocp_console_usecases::ConsoleError::Conflict) => {
            const MESSAGE: &str = "A team with this name already exists. Choose a different name.";
            let fragment =
                pages::admin_teams::create_form_with_error(Some(MESSAGE), &name, &cost, &tokens);
            Ok(fragment_or_error(
                &headers,
                StatusCode::CONFLICT,
                fragment,
                "Team not created",
                MESSAGE,
            ))
        }
        Err(ocp_console_usecases::ConsoleError::InvalidInput) => {
            const MESSAGE: &str = "Team names are 1–64 characters.";
            let fragment =
                pages::admin_teams::create_form_with_error(Some(MESSAGE), &name, &cost, &tokens);
            Ok(fragment_or_error(
                &headers,
                StatusCode::UNPROCESSABLE_ENTITY,
                fragment,
                "Team not created",
                MESSAGE,
            ))
        }
        Err(_) => Err(internal_error()),
    }
}

pub(crate) async fn admin_team_detail<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Query(query): Query<crate::handlers::PeriodQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let view = state
        .ops
        .team_detail(
            identity_clone(&identity),
            TeamId::new(&id),
            ocp_console_usecases::Period::parse(query.period.as_deref()),
            crate::handlers::model_filter(query.model),
        )
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(|| {
            error_document(
                StatusCode::NOT_FOUND,
                "Team not found",
                "That team does not exist or was deleted.",
            )
        })?;
    let detail_state = pages::admin_teams::TeamDetailState::default();
    let period = ocp_console_usecases::Period::parse(query.period.as_deref());
    let mut response = respond(&headers, &identity, "Team", shell::Nav::AdminTeams, || {
        pages::admin_teams::render_detail(&view, &detail_state)
    });
    let base = format!("/admin/teams/{id}");
    crate::handlers::push_canonical_usage_url(
        &headers,
        &mut response,
        &base,
        period,
        view.usage.model_filter.as_deref(),
    );
    Ok(response)
}

pub(crate) async fn update_team<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<TeamForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let team_id = TeamId::new(id);
    let name = form.name.trim().to_owned();
    let cost = form.cost_total_dollars.unwrap_or_default();
    let tokens = form.tokens_total.unwrap_or_default();
    let mut detail_state = pages::admin_teams::TeamDetailState {
        name: Some(name.clone()),
        cost_dollars: Some(cost.clone()),
        tokens: Some(tokens.clone()),
        ..Default::default()
    };
    let policy = match policy_from_fields(Some(&tokens), Some(&cost)) {
        Ok(policy) => policy,
        Err(message) => {
            detail_state.error = Some(message.to_owned());
            return render_team_detail(&state, &headers, &identity, team_id, detail_state).await;
        }
    };
    match state
        .ops
        .update_team(identity_clone(&identity), team_id.clone(), name, policy)
        .await
    {
        Ok(()) => {
            detail_state.notice = Some("Team quota saved.".to_owned());
            detail_state.name = None;
            detail_state.cost_dollars = None;
            detail_state.tokens = None;
            render_team_detail(&state, &headers, &identity, team_id, detail_state).await
        }
        Err(ocp_console_usecases::ConsoleError::Conflict) => {
            detail_state.error =
                Some("A team with this name already exists. Choose a different name.".to_owned());
            render_team_detail(&state, &headers, &identity, team_id, detail_state).await
        }
        Err(ocp_console_usecases::ConsoleError::InvalidInput) => {
            detail_state.error = Some("Team names are 1–64 characters.".to_owned());
            render_team_detail(&state, &headers, &identity, team_id, detail_state).await
        }
        Err(ocp_console_usecases::ConsoleError::NotFound) => Ok(error_document(
            StatusCode::NOT_FOUND,
            "Team not found",
            "That team does not exist or was deleted.",
        )),
        Err(_) => Err(internal_error()),
    }
}

async fn render_team_detail<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    identity: &ocp_console_usecases::ConsoleIdentity,
    team_id: TeamId,
    detail_state: pages::admin_teams::TeamDetailState,
) -> Result<Response, Response> {
    let view = state
        .ops
        .team_detail(
            identity_clone(identity),
            team_id,
            ocp_console_usecases::Period::MonthToDate,
            None,
        )
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(|| {
            error_document(
                StatusCode::NOT_FOUND,
                "Team not found",
                "That team does not exist or was deleted.",
            )
        })?;
    Ok(respond(
        headers,
        identity,
        "Team",
        shell::Nav::AdminTeams,
        || pages::admin_teams::render_detail(&view, &detail_state),
    ))
}

pub(crate) async fn delete_team<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    match state
        .ops
        .delete_team(identity_clone(&identity), TeamId::new(id))
        .await
    {
        Ok(()) => Ok(redirect_or_hx(&headers, "/admin/teams")),
        Err(ocp_console_usecases::ConsoleError::NotFound) => Ok(error_document(
            StatusCode::NOT_FOUND,
            "Team not found",
            "That team does not exist or was already deleted.",
        )),
        Err(_) => Err(internal_error()),
    }
}

#[derive(serde::Deserialize)]
pub(crate) struct MemberForm {
    #[serde(default)]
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
    let user_id = form.user_id.trim();
    if user_id.is_empty() {
        const MESSAGE: &str = "Choose a member from the roster before adding.";
        let fragment = pages::admin_teams::member_error_note(MESSAGE);
        return Ok(fragment_or_error(
            &headers,
            StatusCode::UNPROCESSABLE_ENTITY,
            fragment,
            "Member not added",
            MESSAGE,
        ));
    }
    match state
        .ops
        .add_member(
            identity_clone(&identity),
            TeamId::new(&id),
            UserId::new(user_id),
        )
        .await
    {
        Ok(()) => Ok(redirect_or_hx(&headers, &format!("/admin/teams/{id}"))),
        Err(ocp_console_usecases::ConsoleError::NotFound) => {
            const MESSAGE: &str =
                "That member is not in the roster yet — people appear after their first sign-in.";
            let fragment = pages::admin_teams::member_error_note(MESSAGE);
            Ok(fragment_or_error(
                &headers,
                StatusCode::UNPROCESSABLE_ENTITY,
                fragment,
                "Member not added",
                MESSAGE,
            ))
        }
        Err(_) => Err(internal_error()),
    }
}

pub(crate) async fn remove_member<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path((id, user)): Path<(String, String)>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let team_id = TeamId::new(id);
    state
        .ops
        .remove_member(
            identity_clone(&identity),
            team_id.clone(),
            UserId::new(user),
        )
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound => error_document(
                StatusCode::NOT_FOUND,
                "Member not found",
                "That member is no longer in this team.",
            ),
            _ => internal_error(),
        })?;
    if !is_htmx(&headers) {
        return Ok(redirect_or_hx(
            &headers,
            &format!("/admin/teams/{}", team_id.as_str()),
        ));
    }
    let view = state
        .ops
        .team_detail(
            identity_clone(&identity),
            team_id,
            ocp_console_usecases::Period::MonthToDate,
            None,
        )
        .await
        .map_err(|_| internal_error())?
        .ok_or_else(|| {
            error_document(
                StatusCode::NOT_FOUND,
                "Team not found",
                "That team does not exist or was deleted.",
            )
        })?;
    Ok(Html(pages::admin_teams::members_panel_html(&view)).into_response())
}
