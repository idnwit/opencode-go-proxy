//! `/internal/console/` endpoints: use-case-scoped data for the SSR console.
//!
//! `docs/specs/core/06-account-service.md` member-and-admin rule 1: the
//! console is server-rendered and holds no business state; these endpoints
//! are scoped by use case, authenticated with the service token plus the
//! verified member identity in the trusted `x-ocp-member` header. Rule 3:
//! this is an internal contract — shapes may change whenever the console and
//! the account service deploy together.
//!
//! Scope: member read paths (dashboard, tokens, request history), the
//! token-flow mutations (create, revoke), admin read paths (members, member
//! detail, teams, team detail, fleet), and — in `console_admin.rs` — the
//! admin mutations (private policy, team management, admin token
//! revocation) plus the key-pool screen. The pool assembly renders
//! last-known sync state held in `sync::RuntimeRegistry` through the
//! registry-backed `PoolRuntime`; the provider-neutral account service
//! never polls an upstream.
//!
//! Handlers are generic over the static operations port of `ops.rs`.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ocp_console_usecases::{ConsoleError, ConsoleIdentity, Period, RequestFilters};
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_metering::UsageStatus;
use serde::Deserialize;

use crate::console_json;
use crate::ops::AccountOperations;

/// The trusted header carrying the verified member id.
///
/// Trusted-header form per the spec leaning: the static service token plus
/// `x-ocp-member` over loopback or TLS. The header is never trusted without
/// the service token because the whole surface sits behind the service-auth
/// middleware.
pub const MEMBER_HEADER: &str = "x-ocp-member";

/// Resolves the trusted identity header through the operation port.
pub(crate) async fn resolve_identity<A>(
    ops: &A,
    headers: &axum::http::HeaderMap,
) -> Result<ConsoleIdentity, ConsoleError>
where
    A: AccountOperations + Sync,
{
    let Some(raw) = headers.get(MEMBER_HEADER).and_then(|v| v.to_str().ok()) else {
        return Err(ConsoleError::Unauthenticated);
    };
    ops.resolve_identity(raw.to_owned()).await
}

pub(crate) fn console_failure(error: &ConsoleError) -> Response {
    let status = match error {
        ConsoleError::Unauthenticated => StatusCode::UNAUTHORIZED,
        ConsoleError::Forbidden => StatusCode::FORBIDDEN,
        ConsoleError::NotFound => StatusCode::NOT_FOUND,
        ConsoleError::Conflict => StatusCode::CONFLICT,
        ConsoleError::InvalidInput => StatusCode::BAD_REQUEST,
        ConsoleError::Backend => StatusCode::SERVICE_UNAVAILABLE,
    };
    (status, Json(serde_json::json!({ "error": error.code() }))).into_response()
}

#[derive(Deserialize)]
pub(crate) struct PeriodQuery {
    period: Option<String>,
}

pub(crate) async fn handle_dashboard<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<PeriodQuery>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    let period = Period::parse(query.period.as_deref());
    match ops.dashboard(identity, period).await {
        Ok(view) => Json(console_json::dashboard_json(&view)).into_response(),
        Err(error) => console_failure(&error),
    }
}

pub(crate) async fn handle_tokens_list<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.list_tokens(identity).await {
        Ok(rows) => Json(serde_json::json!({
            "tokens": rows.iter().map(console_json::token_row_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(error) => console_failure(&error),
    }
}

#[derive(Deserialize)]
pub(crate) struct CreateTokenBody {
    name: String,
}

pub(crate) async fn handle_token_create<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Json(body): Json<CreateTokenBody>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    let Ok(name) = TokenName::new(body.name) else {
        return console_failure(&ConsoleError::InvalidInput);
    };
    match ops.create_token(identity, name).await {
        Ok(creation) => {
            let row = creation.metadata();
            Json(serde_json::json!({
                "id": row.id().as_str(),
                "name": row.name().as_str(),
                "created_at_unix": row.created_at_unix(),
                // The single plaintext reveal of token creation; never
                // stored, never logged, never rendered again.
                "plaintext": creation.plaintext().expose(),
            }))
            .into_response()
        }
        Err(error) => console_failure(&error),
    }
}

pub(crate) async fn handle_token_revoke<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.revoke_token(identity, DownstreamKeyId::new(id)).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}

#[derive(Deserialize)]
pub(crate) struct RequestsQuery {
    model: Option<String>,
    status: Option<String>,
    token: Option<String>,
    from_ms: Option<u64>,
    to_ms: Option<u64>,
    cursor: Option<String>,
    limit: Option<usize>,
}

fn parse_status(value: &str) -> Option<UsageStatus> {
    match value {
        "completed" => Some(UsageStatus::Completed),
        "incomplete" => Some(UsageStatus::Incomplete),
        "failed" => Some(UsageStatus::Failed),
        _ => None,
    }
}

pub(crate) async fn handle_requests<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<RequestsQuery>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    let status = match query.status.as_deref() {
        None => None,
        Some(value) => match parse_status(value) {
            Some(status) => Some(status),
            None => return console_failure(&ConsoleError::InvalidInput),
        },
    };
    if query.limit.is_some_and(|limit| !(1..=200).contains(&limit)) {
        return console_failure(&ConsoleError::InvalidInput);
    }
    let filters = RequestFilters {
        model: query.model.clone(),
        status,
        token: query.token.clone(),
        from_ms: query.from_ms,
        to_ms: query.to_ms,
    };
    match ops
        .history(
            identity,
            filters,
            query.cursor.clone(),
            query.limit.unwrap_or(50),
        )
        .await
    {
        Ok(page) => Json(console_json::history_json(&page)).into_response(),
        Err(error) => console_failure(&error),
    }
}

#[derive(Deserialize)]
pub(crate) struct ProvisionBody {
    subject: String,
    email: String,
    display_name: String,
    /// Verified Clerk organization-role claim copied by the console. This is
    /// privilege evidence, not a client-chosen local role: the account
    /// service performs the role resolution and refresh server-side.
    org_role: Option<String>,
}

/// First-sign-in provisioning: the one endpoint that must work before the
/// member exists, so it authenticates the raw trusted header directly rather
/// than resolving through storage. Input shape validation happens inside the
/// member type; role resolution is entirely server-side.
pub(crate) async fn handle_provision<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Json(body): Json<ProvisionBody>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let Some(user_id) = headers.get(MEMBER_HEADER).and_then(|v| v.to_str().ok()) else {
        return console_failure(&ConsoleError::Unauthenticated);
    };
    if user_id.trim().is_empty() {
        return console_failure(&ConsoleError::Unauthenticated);
    }
    match ops
        .provision(
            user_id.to_owned(),
            body.subject,
            body.email,
            body.display_name,
            body.org_role,
        )
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}

pub(crate) async fn handle_admin_members<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.members_list(identity).await {
        Ok(rows) => Json(serde_json::json!({
            "members": rows.iter().map(console_json::admin_member_row_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(error) => console_failure(&error),
    }
}

pub(crate) async fn handle_admin_member<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.member_detail(identity, UserId::new(id)).await {
        Ok(view) => Json(console_json::admin_member_view_json(&view)).into_response(),
        Err(error) => console_failure(&error),
    }
}

pub(crate) async fn handle_admin_fleet<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Query(query): Query<PeriodQuery>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    let period = Period::parse(query.period.as_deref());
    match ops.fleet(identity, period).await {
        Ok(view) => Json(console_json::admin_fleet_json(&view)).into_response(),
        Err(error) => console_failure(&error),
    }
}

pub(crate) async fn handle_admin_teams<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.teams_list(identity).await {
        Ok(rows) => Json(serde_json::json!({
            "teams": rows.iter().map(console_json::admin_team_row_json).collect::<Vec<_>>(),
        }))
        .into_response(),
        Err(error) => console_failure(&error),
    }
}

pub(crate) async fn handle_admin_team<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.team_detail(identity, TeamId::new(id)).await {
        Ok(Some(view)) => Json(console_json::admin_team_view_json(&view)).into_response(),
        Ok(None) => console_failure(&ConsoleError::NotFound),
        Err(error) => console_failure(&error),
    }
}
