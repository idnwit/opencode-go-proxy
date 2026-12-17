//! Console-internal route table: member reads/token flow, admin reads, and
//! provision, over the static operations port.

use std::sync::Arc;

use axum::routing::{Router, delete, get};

use crate::console::{
    handle_admin_fleet, handle_admin_member, handle_admin_members, handle_admin_team,
    handle_admin_teams, handle_dashboard, handle_provision, handle_requests, handle_token_create,
    handle_token_revoke, handle_tokens_list,
};
use crate::ops::AccountOperations;

/// Builds the console-internal router over a concrete operation service.
///
/// Service-token authentication is applied by the composition root over the
/// merged `/internal/` surface; this router carries endpoint logic only.
pub(crate) fn console_router<A>(ops: Arc<A>) -> Router
where
    A: AccountOperations + Send + Sync + 'static,
{
    Router::new()
        .route("/internal/console/dashboard", get(handle_dashboard::<A>))
        .route(
            "/internal/console/tokens",
            get(handle_tokens_list::<A>).post(handle_token_create::<A>),
        )
        .route(
            "/internal/console/tokens/{id}",
            delete(handle_token_revoke::<A>),
        )
        .route("/internal/console/requests", get(handle_requests::<A>))
        .route(
            "/internal/console/provision",
            axum::routing::post(handle_provision::<A>),
        )
        .route(
            "/internal/console/admin/members",
            get(handle_admin_members::<A>),
        )
        .route(
            "/internal/console/admin/members/{id}",
            get(handle_admin_member::<A>),
        )
        .route(
            "/internal/console/admin/fleet",
            get(handle_admin_fleet::<A>),
        )
        .route(
            "/internal/console/admin/teams",
            get(handle_admin_teams::<A>),
        )
        .route(
            "/internal/console/admin/teams/{id}",
            get(handle_admin_team::<A>),
        )
        .merge(crate::console_admin::admin_router::<A>())
        .with_state(ops)
}
