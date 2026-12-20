//! Axum routing, session verification wiring, and the admin guard.
//!
//! `docs/specs/console/01-identity.md` invariant: no console page renders for
//! an unverified session. Every handler passes through [`authenticate`];
//! identity comes only from the verified JWT, never from parameters.
//! Handlers are generic over the static [`ConsoleOperations`] port, whose
//! `+ Send` RPITIT methods let axum prove handler futures `Send`.

use std::sync::Arc;

use axum::http::header::{CACHE_CONTROL, HeaderValue, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Redirect, Response};

use ocp_console_usecases::{ConsoleError, ConsoleIdentity, SessionToken, SessionVerdict};
use ocp_kernel_accounts::Role;
use sycamore::prelude::*;

use crate::ops::ConsoleOperations;
use crate::shell::{MainColumn, Nav};
use crate::ssr;
use crate::{
    WebConfig, handlers, handlers_admin, handlers_pool, handlers_pool_key, handlers_teams,
    handlers_token, shell,
};

/// Console HTTP state shared by every handler.
pub(crate) struct AppState<B: ConsoleOperations> {
    pub(crate) ops: B,
    pub(crate) config: WebConfig,
}

pub(crate) type Shared<B> = Arc<AppState<B>>;

/// Extracts one named non-empty cookie value from headers.
fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    for raw in headers.get_all("cookie") {
        let Ok(header) = raw.to_str() else {
            continue;
        };
        for part in header.split(';') {
            let part = part.trim();
            if let Some(rest) = part.strip_prefix(name)
                && let Some(value) = rest.strip_prefix('=')
                && !value.is_empty()
            {
                return Some(value.to_owned());
            }
        }
    }
    None
}

/// Extracts one named non-empty query parameter value from a URI.
fn query_param(uri: &Uri, name: &str) -> Option<String> {
    let query = uri.query()?;
    for pair in query.split('&') {
        if let Some(rest) = pair.strip_prefix(name)
            && let Some(value) = rest.strip_prefix('=')
            && !value.is_empty()
        {
            return Some(value.to_owned());
        }
    }
    None
}

/// Returns whether the request carries active Clerk client state cookies.
///
/// When `__client_uat=0` and no `__session` exists, Clerk marks the browser as
/// signed out; ignoring `__clerk_db_jwt` in that state avoids an infinite
/// handshake loop.
fn has_clerk_cookies(headers: &HeaderMap) -> bool {
    let has_session = cookie_value(headers, "__session").is_some();
    let client_uat = cookie_value(headers, "__client_uat");
    if client_uat.as_deref() == Some("0") && !has_session {
        return false;
    }
    has_session
        || client_uat.is_some_and(|value| value != "0")
        || cookie_value(headers, "__clerk_db_jwt").is_some()
}

/// Authenticates one request, or produces the redirect response to send.
///
/// Expired or absent sessions with Clerk client state redirect `307` to the
/// handshake endpoint (`docs/specs/console/01-identity.md` sign-in rule 3);
/// returning `__clerk_handshake` tokens are verified and converted into
/// `Set-Cookie` headers before redirecting back; anything else
/// unauthenticated goes to `/sign-in`. Token-auth is never accepted on
/// console routes (`03-member-tokens.md` invariant): only Clerk session state
/// is inspected.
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
    if !state.config.dev_auth()
        && let Some(response) = handshake_callback_response(state, uri, headers, &current_url).await
    {
        return Err(response);
    }

    // Dev mode (`docs/specs/console/01-identity.md` dev-mode rule 1) skips
    // Clerk verification entirely: the token is empty when no cookie exists,
    // and the dev identity adapter still verifies every request as the dev
    // member. In Clerk mode an absent cookie never reaches verification.
    let mut outcome = None;
    if let Some(cookie) = session_token_cookie(headers, state.config.dev_auth()) {
        match verify_session(state, uri, cookie).await? {
            SessionVerdict::Valid(identity) => {
                return provision_identity(state, uri, identity).await;
            }
            SessionVerdict::Expired => {
                outcome = Some(ocp_console_clerk::VerifyOutcome::Expired);
            }
            SessionVerdict::Invalid => {
                tracing::info!(path = %uri.path(), "console auth: session token invalid");
                outcome = Some(ocp_console_clerk::VerifyOutcome::Invalid);
            }
        }
    }
    Err(unauthenticated_redirect(
        state,
        uri,
        headers,
        outcome.as_ref(),
        &current_url,
    ))
}

/// Resolves a returning `__clerk_handshake` token (query or cookie) into the
/// response that converts it into `Set-Cookie` directives.
async fn handshake_callback_response<B: ConsoleOperations>(
    state: &AppState<B>,
    uri: &Uri,
    headers: &HeaderMap,
    current_url: &str,
) -> Option<Response> {
    let handshake_query = query_param(uri, "__clerk_handshake");
    let handshake_cookie = cookie_value(headers, "__clerk_handshake");
    let from_cookie = handshake_query.is_none() && handshake_cookie.is_some();
    let token = handshake_query.or(handshake_cookie)?;
    Some(handle_handshake_callback(state, uri, current_url, token, from_cookie).await)
}

/// Extracts the session token to verify: the `__session` cookie, or an
/// empty token in dev mode so the dev identity adapter still runs.
fn session_token_cookie(headers: &HeaderMap, dev_auth: bool) -> Option<String> {
    match cookie_value(headers, "__session") {
        Some(cookie) => Some(cookie),
        None if dev_auth => Some(String::new()),
        None => None,
    }
}

/// Verifies one session token through the operations port, mapping backend
/// failure to a 500 response.
async fn verify_session<B: ConsoleOperations>(
    state: &AppState<B>,
    uri: &Uri,
    cookie: String,
) -> Result<SessionVerdict, Response> {
    state
        .ops
        .verify(SessionToken::new(cookie))
        .await
        .map_err(|_| {
            tracing::warn!(path = %uri.path(), "console auth: session verify failed");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        })
}

/// Maps a failed or absent session verification onto the redirect the Clerk
/// handshake decision requires.
///
/// The Clerk adapter owns handshake decision and URL construction; the
/// transport only maps them onto HTTP responses.
fn unauthenticated_redirect<B: ConsoleOperations>(
    state: &AppState<B>,
    uri: &Uri,
    headers: &HeaderMap,
    outcome: Option<&ocp_console_clerk::VerifyOutcome>,
    current_url: &str,
) -> Response {
    let active_clerk_cookies = has_clerk_cookies(headers);
    let dev_browser_query = query_param(uri, "__clerk_db_jwt");
    let dev_browser = dev_browser_query
        .clone()
        .or_else(|| cookie_value(headers, "__clerk_db_jwt"));
    let should_pass_db = dev_browser_query.is_some() || active_clerk_cookies;
    let decision = ocp_console_clerk::decide_handshake_with_dev_browser(
        outcome,
        active_clerk_cookies || dev_browser_query.is_some(),
        if should_pass_db {
            dev_browser.as_deref()
        } else {
            None
        },
        state.config.clerk_frontend_api(),
        current_url,
    );
    match decision {
        ocp_console_clerk::HandshakeDecision::Redirect(url) => {
            tracing::info!(
                path = %uri.path(),
                has_dev_browser_query = dev_browser_query.is_some(),
                "console auth: redirecting to Clerk handshake"
            );
            (
                StatusCode::TEMPORARY_REDIRECT,
                [(LOCATION, url), (CACHE_CONTROL, "no-store".to_owned())],
            )
                .into_response()
        }
        ocp_console_clerk::HandshakeDecision::SignIn => {
            tracing::info!(path = %uri.path(), "console auth: redirecting to sign-in");
            Redirect::to("/sign-in").into_response()
        }
    }
}

async fn handle_handshake_callback<B: ConsoleOperations>(
    state: &AppState<B>,
    uri: &Uri,
    current_url: &str,
    token: String,
    from_cookie: bool,
) -> Response {
    match state.ops.resolve_handshake(token).await {
        Ok(directives) => handshake_resolved_response(uri, current_url, directives, from_cookie),
        Err(_) => {
            tracing::warn!(path = %uri.path(), "console auth: handshake verification failed");
            (
                StatusCode::SEE_OTHER,
                [(LOCATION, "/sign-in"), (CACHE_CONTROL, "no-store")],
            )
                .into_response()
        }
    }
}

/// Returns whether the resolved directives carry a non-empty `__session`.
fn directives_carry_session(directives: &[String]) -> bool {
    directives.iter().any(|directive| {
        directive
            .strip_prefix("__session=")
            .and_then(|rest| rest.split(';').next())
            .is_some_and(|value| !value.is_empty())
    })
}

/// Builds the post-handshake redirect response, appending every Clerk
/// `Set-Cookie` directive. A cookie-sourced handshake token is cleared
/// explicitly when Clerk's directives do not already clear it.
fn handshake_resolved_response(
    uri: &Uri,
    current_url: &str,
    directives: Vec<String>,
    from_cookie: bool,
) -> Response {
    let has_session = directives_carry_session(&directives);
    let target = if has_session {
        ocp_console_clerk::strip_clerk_query_params(current_url)
    } else {
        "/sign-in".to_owned()
    };
    tracing::info!(
        path = %uri.path(),
        directive_count = directives.len(),
        has_session,
        "console auth: resolved Clerk handshake"
    );
    let mut response = (
        StatusCode::SEE_OTHER,
        [(LOCATION, target), (CACHE_CONTROL, "no-store".to_owned())],
    )
        .into_response();
    let headers = response.headers_mut();
    let mut clears_handshake_cookie = false;
    for directive in directives {
        if directive.starts_with("__clerk_handshake=") {
            clears_handshake_cookie = true;
        }
        if let Ok(value) = HeaderValue::from_str(&directive) {
            headers.append(SET_COOKIE, value);
        }
    }
    if from_cookie && !clears_handshake_cookie {
        headers.append(
            SET_COOKIE,
            HeaderValue::from_static(
                "__clerk_handshake=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax",
            ),
        );
    }
    response
}

/// Provisions the authenticated member and returns the stored-role identity.
///
/// Disabled members are rejected before any page or htmx action runs; the
/// stored member role is the only authority for admin guards.
async fn provision_identity<B: ConsoleOperations>(
    state: &AppState<B>,
    uri: &Uri,
    identity: ConsoleIdentity,
) -> Result<ConsoleIdentity, Response> {
    state.ops.provision(identity).await.map_err(|error| {
        tracing::warn!(path = %uri.path(), code = error.code(), "console auth: provision failed");
        match error {
            ConsoleError::Unauthenticated => StatusCode::UNAUTHORIZED.into_response(),
            ConsoleError::Forbidden => StatusCode::FORBIDDEN.into_response(),
            _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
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
        .route("/sign-in", get(handlers::sign_in_page::<B>))
        .route("/logout", post(handlers::logout::<B>))
        .route("/static/tokens.css", get(static_tokens_css))
        .route("/static/components.css", get(static_components_css))
        .route("/static/uplot.min.css", get(static_uplot_css))
        .route("/static/htmx.min.js", get(static_htmx_js))
        .route("/static/uplot.min.js", get(static_uplot_js))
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

async fn static_uplot_css() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "text/css")],
        include_str!("../static/uplot.min.css"),
    )
}

async fn static_htmx_js() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/javascript")],
        include_str!("../static/htmx.min.js"),
    )
}

async fn static_uplot_js() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "application/javascript")],
        include_str!("../static/uplot.min.js"),
    )
}
