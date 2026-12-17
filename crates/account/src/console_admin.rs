//! `/internal/console/admin/` mutation and pool endpoints for the thin
//! console.
//!
//! Same trust model as `console.rs` (`docs/specs/core/06-account-service.md`
//! member-and-admin rule 1): service token plus the trusted `x-ocp-member`
//! header, with the admin role resolved server-side inside the reused
//! console use cases — never from the header. Pool endpoints render and
//! mutate last-known sync state: mutations persist to storage and propagate
//! to the proxy's runtime pool on the next sync round (`console/06-key-pool.md`
//! actions rules 1-2).

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, delete, get, post};
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, UserId};
use ocp_kernel_keypool::KeyId;
use serde::Deserialize;

use crate::console::{console_failure, resolve_identity};
use crate::console_json;
use crate::ops::AccountOperations;

/// Builds the admin mutation and pool routes; merged into the console
/// router before the shared `Arc<A>` state is attached.
pub(crate) fn admin_router<A>() -> Router<Arc<A>>
where
    A: AccountOperations + Send + Sync + 'static,
{
    Router::new()
        .route(
            "/internal/console/admin/members/{id}/policy",
            axum::routing::put(handle_set_private_policy::<A>),
        )
        .route(
            "/internal/console/admin/members/{id}/tokens/{token}",
            delete(handle_admin_revoke_token::<A>),
        )
        .route(
            "/internal/console/admin/teams",
            post(handle_team_create::<A>),
        )
        .route(
            "/internal/console/admin/teams/{id}/members",
            post(handle_team_add_member::<A>),
        )
        .route(
            "/internal/console/admin/teams/{id}/members/{user}",
            delete(handle_team_remove_member::<A>),
        )
        .route("/internal/console/admin/pool", get(handle_pool_view::<A>))
        .route(
            "/internal/console/admin/pool/keys",
            post(handle_pool_add_key::<A>),
        )
        .route(
            "/internal/console/admin/pool/keys/{id}/enabled",
            post(handle_pool_set_enabled::<A>),
        )
}

#[derive(Deserialize)]
struct PolicyBody {
    /// Outer `None` (key absent) is malformed input and rejected; an
    /// explicit `null` or present value is wrapped by `deserialize_some`.
    #[serde(default, deserialize_with = "deserialize_some")]
    policy: Option<serde_json::Value>,
}

/// Distinguishes an absent key (`None`, rejected) from `"policy": null`
/// (`Some(Value::Null)`, clears) — plain `Option` collapses the two.
fn deserialize_some<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

async fn handle_set_private_policy<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<PolicyBody>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    let policy = match &body.policy {
        None => {
            return console_failure(&ocp_console_usecases::ConsoleError::InvalidInput);
        }
        Some(serde_json::Value::Null) => None,
        Some(wire) => match console_json::policy_from_wire(wire) {
            Ok(policy) => Some(policy),
            Err(error) => return console_failure(&error),
        },
    };
    match ops
        .set_private_policy(identity, UserId::new(id), policy)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}

async fn handle_admin_revoke_token<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path((id, token)): Path<(String, String)>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops
        .admin_revoke_token(identity, UserId::new(id), DownstreamKeyId::new(token))
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}

#[derive(Deserialize)]
struct CreateTeamBody {
    name: String,
    policy: serde_json::Value,
}

async fn handle_team_create<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Json(body): Json<CreateTeamBody>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    let policy = match console_json::policy_from_wire(&body.policy) {
        Ok(policy) => policy,
        Err(error) => return console_failure(&error),
    };
    match ops.create_team(identity, body.name, policy).await {
        Ok(team_id) => Json(serde_json::json!({ "team_id": team_id.as_str() })).into_response(),
        Err(error) => console_failure(&error),
    }
}

#[derive(Deserialize)]
struct MemberBody {
    user_id: String,
}

async fn handle_team_add_member<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<MemberBody>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops
        .add_team_member(identity, TeamId::new(id), UserId::new(body.user_id))
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}

async fn handle_team_remove_member<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path((id, user)): Path<(String, String)>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops
        .remove_team_member(identity, TeamId::new(id), UserId::new(user))
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}

async fn handle_pool_view<A>(State(ops): State<Arc<A>>, headers: axum::http::HeaderMap) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.pool_view(identity).await {
        Ok(view) => Json(console_json::admin_pool_json(&view)).into_response(),
        Err(error) => console_failure(&error),
    }
}

#[derive(Deserialize)]
struct AddKeyBody {
    /// Plaintext upstream key; transmitted only over the trusted pair
    /// channel and never logged, echoed, or stored anywhere but the pool.
    key: String,
}

async fn handle_pool_add_key<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Json(body): Json<AddKeyBody>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops.add_pool_key(identity, body.key).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}

#[derive(Deserialize)]
struct EnabledBody {
    enabled: bool,
}

async fn handle_pool_set_enabled<A>(
    State(ops): State<Arc<A>>,
    headers: axum::http::HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<EnabledBody>,
) -> Response
where
    A: AccountOperations + Send + Sync + 'static,
{
    let identity = match resolve_identity(ops.as_ref(), &headers).await {
        Ok(identity) => identity,
        Err(error) => return console_failure(&error),
    };
    match ops
        .set_pool_key_enabled(identity, KeyId::new(id), body.enabled)
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => console_failure(&error),
    }
}
