//! Axum routing, session verification wiring, and the admin guard.
//!
//! `docs/specs/console/01-identity.md` invariant: no console page renders for
//! an unverified session. Every handler passes through [`authenticate`];
//! identity comes only from the verified JWT, never from parameters.
//! Handlers are non-generic over the erased [`ConsoleOps`] surface so axum
//! can prove futures `Send` (see `ops.rs`).

use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Redirect, Response};

use ocp_console_usecases::{ConsoleIdentity, SessionToken, SessionVerdict};
use ocp_kernel_accounts::Role;

use crate::ops::ConsoleOps;
use crate::{WebConfig, handlers, handlers_teams, shell};

/// Console HTTP state shared by every handler.
pub(crate) struct AppState {
    pub(crate) ops: ConsoleOps,
    pub(crate) config: WebConfig,
}

pub(crate) type Shared = Arc<AppState>;

/// Extracts the `__session` cookie value from headers.
fn session_cookie(headers: &HeaderMap) -> Option<String> {
    let header = headers.get("cookie")?.to_str().ok()?;
    for part in header.split(';') {
        let part = part.trim();
        if let Some(value) = part.strip_prefix("__session=")
            && !value.is_empty()
        {
            return Some(value.to_owned());
        }
    }
    None
}

/// Returns whether the request carries any Clerk client state cookies.
fn has_clerk_cookies(headers: &HeaderMap) -> bool {
    let Some(header) = headers.get("cookie").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    header.contains("__client_uat")
        || header.contains("__clerk_db_jwt")
        || header.contains("__session")
}

/// Authenticates one request, or produces the redirect response to send.
///
/// Expired or absent sessions with Clerk client cookies redirect `307` to the
/// handshake endpoint (`docs/specs/console/01-identity.md` sign-in rule 3);
/// anything else unauthenticated goes to `/sign-in`. Token-auth is never
/// accepted on console routes (`03-member-tokens.md` invariant): only the
/// `__session` cookie is inspected.
pub(crate) async fn authenticate(
    state: &AppState,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<ConsoleIdentity, Response> {
    let current_url = format!("{}{}", state.config.public_base_url(), uri.path());
    let handshake = || {
        let url = format!(
            "{}/v1/client/handshake?redirect_url={}",
            state.config.clerk_frontend_api().trim_end_matches('/'),
            crate::url_encode(&current_url),
        );
        (
            StatusCode::TEMPORARY_REDIRECT,
            [(axum::http::header::LOCATION, url)],
        )
            .into_response()
    };
    let sign_in = || Redirect::to("/sign-in").into_response();
    let Some(cookie) = session_cookie(headers) else {
        if has_clerk_cookies(headers) {
            return Err(handshake());
        }
        return Err(sign_in());
    };
    let verdict = (state.ops.verify)(SessionToken::new(cookie))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
    match verdict {
        SessionVerdict::Valid(identity) => Ok(identity),
        SessionVerdict::Expired => Err(handshake()),
        SessionVerdict::Invalid => Err(sign_in()),
    }
}

/// Requires the admin role; `/admin` routes return 403 for members.
pub(crate) fn require_admin(identity: &ConsoleIdentity) -> Result<(), Response> {
    if identity.role() == Role::Admin {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, Html(forbidden_page())).into_response())
    }
}

fn forbidden_page() -> String {
    shell::main_column(
        r#"    <header class="title-row"><h1>Forbidden</h1></header>
    <div class="empty-state"><p>This console area requires the admin role.</p></div>"#,
    )
}

/// Wraps one main fragment in the full shell for plain navigation, or returns
/// the bare fragment for htmx requests (`HX-Request` awareness).
pub(crate) fn respond(
    headers: &HeaderMap,
    identity: &ConsoleIdentity,
    title: &str,
    nav: shell::Nav,
    main: String,
) -> Html<String> {
    if headers.contains_key("hx-request") {
        return Html(main);
    }
    Html(shell::document_shell(
        title,
        nav,
        identity.user_id().as_str(),
        identity.role() == Role::Admin,
        &main,
    ))
}

pub(crate) fn internal_error() -> Response {
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

/// Builds the axum router for the console from erased operations.
pub(crate) fn build(ops: ConsoleOps, config: WebConfig) -> axum::Router {
    use axum::routing::{delete, get, post};
    let state = Arc::new(AppState { ops, config });
    axum::Router::new()
        .route("/", get(handlers::dashboard))
        .route(
            "/tokens",
            get(handlers::tokens_page).post(handlers::create_token),
        )
        .route("/tokens/new", get(handlers::token_form))
        .route("/tokens/{id}", delete(handlers::revoke_token))
        .route("/requests", get(handlers::requests_page))
        .route("/requests/{id}", get(handlers::request_drawer))
        .route("/admin/usage", get(handlers::admin_usage))
        .route("/admin/members", get(handlers::admin_members))
        .route("/admin/members/{id}", get(handlers::admin_member_detail))
        .route("/admin/members/{id}/quota", post(handlers::edit_quota))
        .route(
            "/admin/teams",
            get(handlers_teams::admin_teams).post(handlers_teams::create_team),
        )
        .route("/admin/teams/new", get(handlers_teams::team_form))
        .route("/admin/teams/{id}", get(handlers_teams::admin_team_detail))
        .route(
            "/admin/teams/{id}/members",
            post(handlers_teams::add_member),
        )
        .route(
            "/admin/teams/{id}/members/{user}",
            delete(handlers_teams::remove_member),
        )
        .route("/sign-in", get(handlers::sign_in_page))
        .route("/logout", post(handlers::logout))
        .route("/static/tokens.css", get(static_tokens_css))
        .route("/static/components.css", get(static_components_css))
        .with_state(state)
}

async fn static_tokens_css() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/css")],
        include_str!("../static/tokens.css"),
    )
}

async fn static_components_css() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/css")],
        include_str!("../static/components.css"),
    )
}
