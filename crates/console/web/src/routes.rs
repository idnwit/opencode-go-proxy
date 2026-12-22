//! Axum routing, session verification wiring, and the admin guard.
//!
//! `docs/specs/console/01-identity.md` invariant: no console page renders for
//! an unverified session. Every handler passes through [`authenticate`];
//! identity comes only from the verified JWT, never from parameters.
//! Handlers are generic over the static [`ConsoleOperations`] port, whose
//! `+ Send` RPITIT methods let axum prove handler futures `Send`.

mod respond;
mod session;

use std::sync::Arc;

use crate::ops::ConsoleOperations;
use crate::routes_aliases::alias_routes;
use crate::routes_static::static_routes;
use crate::{
    WebConfig, handlers, handlers_admin, handlers_pool, handlers_pool_key, handlers_session,
    handlers_teams, handlers_token,
};

pub(crate) use respond::{
    error_document, fragment_or_error, internal_error, is_htmx, no_store, redirect_or_hx,
    require_admin, respond,
};
pub(crate) use session::authenticate;

/// Console HTTP state shared by every handler.
pub(crate) struct AppState<B: ConsoleOperations> {
    pub(crate) ops: B,
    pub(crate) config: WebConfig,
}

pub(crate) type Shared<B> = Arc<AppState<B>>;

/// Builds the axum router for the console over a concrete operations port.
pub(crate) fn build<B: ConsoleOperations>(ops: B, config: WebConfig) -> axum::Router {
    let state = Arc::new(AppState { ops, config });
    member_routes::<B>()
        .merge(admin_routes::<B>())
        .with_state(state)
}

fn member_routes<B: ConsoleOperations>() -> axum::Router<Shared<B>> {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/", get(handlers::dashboard::<B>))
        .route(
            "/tokens",
            get(handlers::tokens_page::<B>).post(handlers::create_token::<B>),
        )
        .route("/tokens/new", get(handlers::token_form::<B>))
        .route("/tokens/{id}", delete(handlers::revoke_token::<B>))
        .route(
            "/tokens/{id}/regenerate",
            post(handlers::regenerate_token::<B>),
        )
        .route(
            "/tokens/{id}/trace/enable",
            post(handlers::enable_token_trace::<B>),
        )
        .route(
            "/tokens/{id}/trace/disable",
            post(handlers::disable_token_trace::<B>),
        )
        // Token usage detail (unified anatomy): additive GET on the same
        // path as the revoke DELETE mutation — disjoint method sets merge.
        // Wired here because the clippy gate forbids the dead code an
        // unwired handler would leave; coordinator may relocate on conflict.
        .route(
            handlers_token::TOKEN_USAGE_PATH,
            get(handlers_token::token_usage_page::<B>),
        )
        .route("/requests", get(handlers::requests_page::<B>))
        .route("/how-to-use", get(handlers::how_to_use_page::<B>))
        .route("/requests/{id}", get(handlers::request_drawer::<B>))
        .route("/admin/usage", get(handlers::admin_usage::<B>))
        .route("/sign-in", get(handlers_session::sign_in_page::<B>))
        .route("/logout", post(handlers_session::logout::<B>))
        .merge(static_routes())
}

fn admin_routes<B: ConsoleOperations>() -> axum::Router<Shared<B>> {
    use axum::routing::{delete, get, post};
    axum::Router::new()
        .route("/admin/members", get(handlers_admin::admin_members::<B>))
        .route(
            "/admin/members/{id}",
            get(handlers_admin::admin_member_detail::<B>),
        )
        .route(
            "/admin/members/{id}/quota",
            post(handlers_admin::edit_quota::<B>),
        )
        .route(
            "/admin/members/{id}/role/grant",
            post(handlers_admin::grant_member_admin::<B>),
        )
        .route(
            "/admin/members/{id}/role/revoke",
            post(handlers_admin::revoke_member_admin::<B>),
        )
        .route(
            "/admin/members/{id}/active/enable",
            post(handlers_admin::enable_member::<B>),
        )
        .route(
            "/admin/members/{id}/active/disable",
            post(handlers_admin::disable_member::<B>),
        )
        .route(
            "/admin/members/{id}/trace/enable",
            post(handlers_admin::enable_member_trace::<B>),
        )
        .route(
            "/admin/members/{id}/trace/disable",
            post(handlers_admin::disable_member_trace::<B>),
        )
        .route(
            "/admin/members/{id}/tokens/{token}",
            delete(handlers_admin::admin_revoke_token::<B>),
        )
        .route(
            "/admin/members/{id}/tokens/{token}/trace/enable",
            post(handlers_admin::enable_member_token_trace::<B>),
        )
        .route(
            "/admin/members/{id}/tokens/{token}/trace/disable",
            post(handlers_admin::disable_member_token_trace::<B>),
        )
        .route(
            "/admin/teams",
            get(handlers_teams::admin_teams::<B>).post(handlers_teams::create_team::<B>),
        )
        .route("/admin/teams/new", get(handlers_teams::team_form::<B>))
        .route(
            "/admin/teams/{id}",
            get(handlers_teams::admin_team_detail::<B>).post(handlers_teams::update_team::<B>),
        )
        .route(
            "/admin/teams/{id}/delete",
            post(handlers_teams::delete_team::<B>),
        )
        .route(
            "/admin/teams/{id}/members",
            post(handlers_teams::add_member::<B>),
        )
        .route(
            "/admin/teams/{id}/members/{user}",
            delete(handlers_teams::remove_member::<B>),
        )
        .route("/admin/pool", get(handlers_pool::admin_pool::<B>))
        .route("/admin/pool/live", get(handlers_pool::admin_pool_live::<B>))
        .route(
            "/admin/pool/keys/new",
            get(handlers_pool::add_key_form::<B>),
        )
        .route("/admin/pool/keys", post(handlers_pool::add_key::<B>))
        .route(
            "/admin/pool/keys/{id}",
            delete(handlers_pool::delete_key::<B>),
        )
        .route(
            "/admin/pool/keys/{id}/disable",
            post(handlers_pool::disable_key::<B>),
        )
        .route(
            "/admin/pool/keys/{id}/enable",
            post(handlers_pool::enable_key::<B>),
        )
        .route(
            "/admin/pool/keys/{id}/free-models/disable",
            post(handlers_pool::disable_free_models::<B>),
        )
        .route(
            "/admin/pool/keys/{id}/free-models/enable",
            post(handlers_pool::enable_free_models::<B>),
        )
        .route(
            "/admin/pool/keys/{id}/trace/disable",
            post(handlers_pool::disable_trace::<B>),
        )
        .route(
            "/admin/pool/keys/{id}/trace/enable",
            post(handlers_pool::enable_trace::<B>),
        )
        // Pool-key usage detail (unified anatomy flagship): additive GET on
        // the same path as the DELETE mutation — disjoint method sets merge.
        // Added here because the clippy gate forbids the dead code an
        // unwired handler would leave; coordinator may relocate on conflict.
        .route(
            handlers_pool_key::POOL_KEY_USAGE_ROUTE,
            get(handlers_pool_key::pool_key_detail::<B>),
        )
        .route(
            handlers_pool_key::POOL_KEY_METER_REFRESH_ROUTE,
            post(handlers_pool_key::pool_key_meter_refresh::<B>),
        )
        .merge(alias_routes())
}
