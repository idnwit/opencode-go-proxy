//! Admin member handlers: list, drill-down, quota editing, token revocation.

use axum::extract::{Form, Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};

use ocp_console_usecases::{ConsoleIdentity, RequestFilters};
use ocp_kernel_accounts::{DownstreamKeyId, Role, UserId};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};

use crate::handlers::identity_clone;
use crate::ops::ConsoleOperations;
use crate::pages;
use crate::routes::{Shared, authenticate, internal_error, require_admin, respond};
use crate::shell;

pub(crate) async fn admin_members<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Result<Html<String>, Response> {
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
) -> Result<Html<String>, Response> {
    let identity = authenticate(&state, &headers, &uri).await?;
    require_admin(&identity)?;
    let user = UserId::new(id);
    let view = state
        .ops
        .member_detail(identity_clone(&identity), user.clone())
        .await
        .map_err(|_| internal_error())?;
    let as_member = ConsoleIdentity::new(user, Role::Member, identity.session_id().to_owned());
    let recent = state
        .ops
        .history(as_member, RequestFilters::default(), None, 10)
        .await
        .map(|page| page.rows)
        .unwrap_or_default();
    Ok(respond(
        &headers,
        &identity,
        "Member",
        shell::Nav::AdminMembers,
        || pages::admin_members::render_detail(&view, &recent, state.ops.now_unix()),
    ))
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
    // htmx targets `main`: re-render the drill-down so the revoked state
    // shows immediately, mirroring the quota-edit roundtrip.
    let view = state
        .ops
        .member_detail(identity_clone(&identity), user)
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Member",
        shell::Nav::AdminMembers,
        || pages::admin_members::render_detail(&view, &[], state.ops.now_unix()),
    )
    .into_response())
}

#[derive(serde::Deserialize)]
pub(crate) struct QuotaForm {
    tokens_total: Option<String>,
    cost_total_dollars: Option<String>,
}

fn policy_from_form(form: &QuotaForm) -> Result<Option<QuotaPolicy>, Response> {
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
    Ok(if dimensions.is_empty() {
        None
    } else {
        Some(QuotaPolicy::from_dimensions(dimensions))
    })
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
    let policy = policy_from_form(&form)?;
    state
        .ops
        .set_private_policy(identity_clone(&identity), user.clone(), policy)
        .await
        .map_err(|_| internal_error())?;
    let view = state
        .ops
        .member_detail(identity_clone(&identity), user)
        .await
        .map_err(|_| internal_error())?;
    Ok(respond(
        &headers,
        &identity,
        "Member",
        shell::Nav::AdminMembers,
        || pages::admin_members::render_detail(&view, &[], state.ops.now_unix()),
    )
    .into_response())
}
