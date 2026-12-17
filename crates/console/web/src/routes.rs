//! Axum routing, session verification wiring, and the admin guard.
//!
//! `docs/specs/console/01-identity.md` invariant: no console page renders for
//! an unverified session. Every handler passes through [`authenticate`];
//! identity comes only from the verified JWT, never from parameters.
//! Handlers are generic over the static [`ConsoleOperations`] port, whose
//! `+ Send` RPITIT methods let axum prove handler futures `Send`.

use std::sync::Arc;

use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Redirect, Response};

use ocp_console_usecases::{ConsoleError, ConsoleIdentity, SessionToken, SessionVerdict};
use ocp_kernel_accounts::Role;
use sycamore::prelude::*;

use crate::ops::ConsoleOperations;
use crate::shell::{MainColumn, Nav};
use crate::ssr;
use crate::{WebConfig, handlers, handlers_admin, handlers_pool, handlers_teams, shell};

/// Console HTTP state shared by every handler.
pub(crate) struct AppState<B: ConsoleOperations> {
    pub(crate) ops: B,
    pub(crate) config: WebConfig,
}

pub(crate) type Shared<B> = Arc<AppState<B>>;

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
pub(crate) async fn authenticate<B: ConsoleOperations>(
    state: &AppState<B>,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<ConsoleIdentity, Response> {
    // The return destination keeps the query string: dashboard and history
    // state lives in the URL (`04-usage-views.md` rule 6), so dropping it
    // would silently reset shareable views after a handshake roundtrip.
    let current_url = format!(
        "{}{}",
        state.config.public_base_url(),
        uri.path_and_query()
            .map(axum::http::uri::PathAndQuery::as_str)
            .unwrap_or_else(|| uri.path())
    );
    // Dev mode (`docs/specs/console/01-identity.md` dev-mode rule 1) skips
    // Clerk verification entirely: the token is empty when no cookie exists,
    // and the dev identity adapter still verifies every request as the dev
    // member. In Clerk mode an absent cookie never reaches verification.
    let token = match session_cookie(headers) {
        Some(cookie) => Some(cookie),
        None if state.config.dev_auth() => Some(String::new()),
        None => None,
    };
    let outcome = match token {
        None => None,
        Some(cookie) => {
            let verdict = state
                .ops
                .verify(SessionToken::new(cookie))
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())?;
            match verdict {
                SessionVerdict::Valid(identity) => {
                    return provision_identity(state, identity).await;
                }
                SessionVerdict::Expired => Some(ocp_console_clerk::VerifyOutcome::Expired),
                SessionVerdict::Invalid => Some(ocp_console_clerk::VerifyOutcome::Invalid),
            }
        }
    };
    // The Clerk adapter owns handshake decision and URL construction; the
    // transport only maps them onto HTTP responses.
    match ocp_console_clerk::decide_handshake(
        outcome.as_ref(),
        has_clerk_cookies(headers),
        state.config.clerk_frontend_api(),
        &current_url,
    ) {
        ocp_console_clerk::HandshakeDecision::Redirect(url) => Err((
            StatusCode::TEMPORARY_REDIRECT,
            [(axum::http::header::LOCATION, url)],
        )
            .into_response()),
        ocp_console_clerk::HandshakeDecision::SignIn => {
            Err(Redirect::to("/sign-in").into_response())
        }
    }
}

/// Provisions the authenticated member and returns the stored-role identity.
///
/// Disabled members are rejected before any page or htmx action runs; the
/// stored member role is the only authority for admin guards.
async fn provision_identity<B: ConsoleOperations>(
    state: &AppState<B>,
    identity: ConsoleIdentity,
) -> Result<ConsoleIdentity, Response> {
    state
        .ops
        .provision(identity)
        .await
        .map_err(|error| match error {
            ConsoleError::Unauthenticated => StatusCode::UNAUTHORIZED.into_response(),
            ConsoleError::Forbidden => StatusCode::FORBIDDEN.into_response(),
            _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        })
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
    ssr::render(|| {
        view! {
            MainColumn {
                header(class="fe-pagehead") { h1(class="fe-pagehead__title") { "Forbidden" } }
                div(class="fe-empty") {
                    p(class="fe-empty__body") { "This console area requires the admin role." }
                }
            }
        }
    })
}

/// Returns whether the request came from htmx.
pub(crate) fn is_htmx(headers: &HeaderMap) -> bool {
    headers.contains_key("hx-request")
}

/// Wraps one main fragment in the full shell for plain navigation, or returns
/// the bare fragment for htmx requests (`HX-Request` awareness).
///
/// Fragment responses carry `HX-Reswap: outerHTML`: every page renders one
/// `<main class="content">`, so swapping the fragment with the default
/// `innerHTML` strategy would nest a second `<main>` inside the existing one.
pub(crate) fn respond(
    headers: &HeaderMap,
    identity: &ConsoleIdentity,
    title: &str,
    nav: Nav,
    main: impl FnOnce() -> View,
) -> Response {
    if is_htmx(headers) {
        let mut response = Html(ssr::render(main)).into_response();
        response.headers_mut().insert(
            axum::http::header::HeaderName::from_static("hx-reswap"),
            axum::http::HeaderValue::from_static("outerHTML"),
        );
        return response;
    }
    // The sidebar shows the verified email claim when the token carries one,
    // falling back to the opaque user id — both derive only from the JWT.
    let display = identity
        .email()
        .unwrap_or_else(|| identity.user_id().as_str())
        .to_owned();
    let admin = identity.role() == Role::Admin;
    let title = title.to_owned();
    Html(ssr::render_document(move || {
        let main = main();
        shell::document_shell(&title, nav, &display, admin, main)
    }))
    .into_response()
}

/// Redirects a successful form mutation: htmx gets `HX-Redirect` so the
/// browser performs a full navigation instead of swapping a whole page into
/// a modal or detail target; plain form posts get a `303`.
pub(crate) fn redirect_or_hx(headers: &HeaderMap, location: &str) -> Response {
    if is_htmx(headers) {
        let mut response = StatusCode::OK.into_response();
        if let Ok(value) = axum::http::HeaderValue::from_str(location) {
            response.headers_mut().insert(
                axum::http::header::HeaderName::from_static("hx-redirect"),
                value,
            );
        }
        return response;
    }
    Redirect::to(location).into_response()
}

/// Returns a styled standalone error document for non-htmx form failures
/// while keeping a `200` fragment for htmx so htmx swaps the message visibly.
pub(crate) fn fragment_or_error(
    headers: &HeaderMap,
    status: StatusCode,
    fragment: String,
    title: &'static str,
    message: &'static str,
) -> Response {
    if is_htmx(headers) {
        return (StatusCode::OK, Html(fragment)).into_response();
    }
    error_document(status, title, message)
}

/// Standalone styled error page for direct form submissions and unknown
/// routes that do not render through the app shell.
pub(crate) fn error_document(
    status: StatusCode,
    title: &'static str,
    message: &'static str,
) -> Response {
    let body = ssr::render_document(move || {
        view! {
            html(lang="en") {
                head {
                    meta(charset="utf-8")
                    meta(name="viewport", content="width=device-width, initial-scale=1")
                    meta(name="color-scheme", content="dark")
                    title { (format!("{title} · opencode-go-proxy")) }
                    link(rel="stylesheet", href="/static/tokens.css")
                    link(rel="stylesheet", href="/static/components.css")
                }
                body(class="fe-root") {
                    div(class="fe-auth") {
                        div(class="fe-auth__card") {
                            div(class="fe-auth__brand") {
                                span(class="fe-mark") {}
                                "opencode-go-proxy"
                            }
                            h1(class="fe-auth__title") { (title) }
                            p(class="fe-muted") { (message) }
                            a(class="fe-btn fe-btn--primary", href="/") { "Back to console" }
                        }
                    }
                }
            }
        }
    });
    (status, Html(body)).into_response()
}

pub(crate) fn internal_error() -> Response {
    StatusCode::INTERNAL_SERVER_ERROR.into_response()
}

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
        .route("/requests", get(handlers::requests_page::<B>))
        .route("/requests/{id}", get(handlers::request_drawer::<B>))
        .route("/admin/usage", get(handlers::admin_usage::<B>))
        .route("/sign-in", get(handlers::sign_in_page::<B>))
        .route("/logout", post(handlers::logout::<B>))
        .route("/static/tokens.css", get(static_tokens_css))
        .route("/static/components.css", get(static_components_css))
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
