//! Admin member handlers: list, drill-down, quota editing, token revocation.

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};

use ocp_console_usecases::{ConsoleIdentity, RequestFilters, RequestRow};
use ocp_kernel_accounts::{DownstreamKeyId, Role, UserId};

use crate::handlers::identity_clone;
use crate::handlers_teams::policy_from_field;
use crate::ops::ConsoleOperations;
use crate::pages;
use crate::pages::admin_members::MemberDetailState;
use crate::routes::{
    Shared, authenticate, error_document, internal_error, is_htmx, require_admin, respond,
};
use crate::shell;

pub(crate) async fn admin_members<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let rows = state
        .ops
        .members_list(identity_clone(&identity))
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Members",
        shell::Nav::AdminMembers,
        || pages::admin_members::render_list(&rows),
    ))
}

pub(crate) async fn admin_member_detail<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Query(query): Query<crate::handlers::PeriodQuery>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    render_member_detail(
        &state,
        &headers,
        &identity,
        UserId::new(id),
        MemberDetailState::default(),
        ocp_console_usecases::Period::parse(query.period.as_deref()),
        crate::handlers::model_filter(query.model),
    )
    .await
}

/// Reads the member's newest requests; `None` when the read failed, so the
/// page shows an error state instead of claiming an empty history.
async fn recent_history<B: ConsoleOperations>(
    state: &Shared<B>,
    identity: &ConsoleIdentity,
    user: &UserId,
) -> Option<Vec<RequestRow>> {
    let as_member =
        ConsoleIdentity::new(user.clone(), Role::Member, identity.session_id().to_owned());
    state
        .ops
        .history(as_member, RequestFilters::default(), None, 10)
        .await
        .inspect_err(|error| {
            tracing::warn!(code = error.code(), "console: member history read failed");
        })
        .ok()
        .map(|page| page.rows)
}

async fn render_member_detail<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    identity: &ConsoleIdentity,
    user: UserId,
    detail_state: MemberDetailState,
    period: ocp_console_usecases::Period,
    model: Option<String>,
) -> Result<Response, Response> {
    let view = state
        .ops
        .member_detail(identity_clone(identity), user.clone(), period, model)
        .await
        .map_err(|_| internal_error())?;
    let recent = recent_history(state, identity, &user).await;
    let mut response = respond(
        headers,
        identity,
        "Member",
        shell::Nav::AdminMembers,
        || {
            pages::admin_members::render_detail(
                &view,
                recent.as_deref(),
                state.ops.now_unix(),
                &detail_state,
            )
        },
    );
    let base = format!("/admin/members/{}", user.as_str());
    crate::handlers::push_canonical_usage_url(
        headers,
        &mut response,
        &base,
        period,
        view.usage_view.model_filter.as_deref(),
    );
    Ok(response)
}

pub(crate) async fn admin_revoke_token<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path((id, token)): Path<(String, String)>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    state
        .ops
        .admin_revoke_token(
            identity_clone(&identity),
            user.clone(),
            DownstreamKeyId::new(token),
        )
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound => StatusCode::NOT_FOUND.into_response(),
            _ => internal_error(),
        })?;
    // htmx targets `main` and swaps outerHTML: re-render the drill-down so
    // the revoked state shows immediately without dropping request history.
    render_member_detail(
        &state,
        &headers,
        &identity,
        user,
        MemberDetailState::default(),
        ocp_console_usecases::Period::MonthToDate,
        None,
    )
    .await
}

#[derive(serde::Deserialize)]
pub(crate) struct QuotaForm {
    cost_total_dollars: Option<String>,
}

pub(crate) async fn edit_quota<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
    Form(form): Form<QuotaForm>,
) -> Result<Response, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    let cost_raw = form.cost_total_dollars.unwrap_or_default();
    let mut detail_state = MemberDetailState {
        cost_dollars: Some(cost_raw.clone()),
        ..Default::default()
    };
    let policy = if cost_raw.trim().is_empty() {
        None
    } else {
        match policy_from_field(Some(&cost_raw)) {
            Ok(policy) => Some(policy),
            Err(message) => {
                if !is_htmx(&headers) {
                    return Ok(error_document(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "Quota not saved",
                        message,
                    ));
                }
                detail_state.error = Some(message.to_owned());
                return render_member_detail(
                    &state,
                    &headers,
                    &identity,
                    user,
                    detail_state,
                    ocp_console_usecases::Period::MonthToDate,
                    None,
                )
                .await;
            }
        }
    };
    state
        .ops
        .set_private_policy(identity_clone(&identity), user.clone(), policy)
        .await
        .map_err(|_| internal_error())?;
    detail_state.notice = Some("Private quota saved.".to_owned());
    detail_state.cost_dollars = None;
    render_member_detail(
        &state,
        &headers,
        &identity,
        user,
        detail_state,
        ocp_console_usecases::Period::MonthToDate,
        None,
    )
    .await
}

fn member_flag_error(error: ocp_console_usecases::ConsoleError) -> Response {
    match error {
        ocp_console_usecases::ConsoleError::NotFound => StatusCode::NOT_FOUND.into_response(),
        ocp_console_usecases::ConsoleError::Forbidden => StatusCode::FORBIDDEN.into_response(),
        ocp_console_usecases::ConsoleError::Conflict => StatusCode::CONFLICT.into_response(),
        _ => internal_error(),
    }
}

async fn set_member_role<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    role: Role,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    state
        .ops
        .set_member_role(identity_clone(&identity), user.clone(), role)
        .await
        .map_err(member_flag_error)?;
    render_member_detail(
        state,
        headers,
        &identity,
        user,
        MemberDetailState::default(),
        ocp_console_usecases::Period::MonthToDate,
        None,
    )
    .await
}

pub(crate) async fn grant_member_admin<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_member_role(&state, &headers, &uri, id, Role::Admin).await
}

pub(crate) async fn revoke_member_admin<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_member_role(&state, &headers, &uri, id, Role::Member).await
}

async fn set_member_enabled<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    enabled: bool,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    state
        .ops
        .set_member_enabled(identity_clone(&identity), user.clone(), enabled)
        .await
        .map_err(member_flag_error)?;
    render_member_detail(
        state,
        headers,
        &identity,
        user,
        MemberDetailState::default(),
        ocp_console_usecases::Period::MonthToDate,
        None,
    )
    .await
}

pub(crate) async fn enable_member<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_member_enabled(&state, &headers, &uri, id, true).await
}

pub(crate) async fn disable_member<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_member_enabled(&state, &headers, &uri, id, false).await
}

async fn set_member_trace<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    enabled: bool,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    state
        .ops
        .set_member_trace_enabled(identity_clone(&identity), user.clone(), enabled)
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound => StatusCode::NOT_FOUND.into_response(),
            _ => internal_error(),
        })?;
    render_member_detail(
        state,
        headers,
        &identity,
        user,
        MemberDetailState::default(),
        ocp_console_usecases::Period::MonthToDate,
        None,
    )
    .await
}

pub(crate) async fn enable_member_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_member_trace(&state, &headers, &uri, id, true).await
}

pub(crate) async fn disable_member_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path(id): Path<String>,
) -> Result<Response, Response> {
    set_member_trace(&state, &headers, &uri, id, false).await
}

async fn set_member_token_trace<B: ConsoleOperations>(
    state: &Shared<B>,
    headers: &HeaderMap,
    uri: &Uri,
    id: String,
    token: String,
    enabled: bool,
) -> Result<Response, Response> {
    let identity = authenticate(state, headers, uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    state
        .ops
        .set_token_trace_enabled(
            identity_clone(&identity),
            DownstreamKeyId::new(token),
            enabled,
        )
        .await
        .map_err(|error| match error {
            ocp_console_usecases::ConsoleError::NotFound => StatusCode::NOT_FOUND.into_response(),
            _ => internal_error(),
        })?;
    render_member_detail(
        state,
        headers,
        &identity,
        user,
        MemberDetailState::default(),
        ocp_console_usecases::Period::MonthToDate,
        None,
    )
    .await
}

pub(crate) async fn enable_member_token_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path((id, token)): Path<(String, String)>,
) -> Result<Response, Response> {
    set_member_token_trace(&state, &headers, &uri, id, token, true).await
}

pub(crate) async fn disable_member_token_trace<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
    Path((id, token)): Path<(String, String)>,
) -> Result<Response, Response> {
    set_member_token_trace(&state, &headers, &uri, id, token, false).await
}
