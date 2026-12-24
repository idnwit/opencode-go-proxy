//! Model-alias admin routes.
//!
//! Split from `routes.rs` so the central router file stops growing while it is
//! already over the legacy size budget. Route behavior stays unchanged.

use axum::routing::{get, post};

use crate::ops::ConsoleOperations;
use crate::routes::Shared;
use crate::{handlers_alias_target_form, handlers_aliases};

/// Routes under `/admin/aliases`.
pub(crate) fn alias_routes<B: ConsoleOperations>() -> axum::Router<Shared<B>> {
    axum::Router::new()
        .route(
            "/admin/aliases",
            get(handlers_aliases::admin_aliases::<B>).post(handlers_aliases::create_alias::<B>),
        )
        .route(
            "/admin/aliases/{id}",
            get(handlers_aliases::alias_detail::<B>),
        )
        .route(
            "/admin/aliases/{id}/delete",
            post(handlers_aliases::delete_alias::<B>),
        )
        .route(
            "/admin/aliases/{id}/enabled",
            post(handlers_aliases::set_alias_enabled::<B>),
        )
        .route(
            "/admin/aliases/{id}/targets",
            post(handlers_aliases::add_alias_target::<B>),
        )
        .route(
            "/admin/aliases/{id}/targets/weight",
            post(handlers_aliases::set_alias_target_weight::<B>),
        )
        .route(
            "/admin/aliases/{id}/targets/native-stop",
            post(handlers_alias_target_form::set_alias_target_native_stop::<B>),
        )
        .route(
            "/admin/aliases/{id}/targets/remove",
            post(handlers_aliases::remove_alias_target::<B>),
        )
        .route(
            "/admin/aliases/{id}/target-form",
            get(handlers_alias_target_form::alias_target_form::<B>),
        )
}
