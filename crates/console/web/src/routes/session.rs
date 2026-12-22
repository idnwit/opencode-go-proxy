//! Session verification, Clerk handshake, and identity provisioning.

use axum::http::header::{CACHE_CONTROL, HeaderValue, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use ocp_console_usecases::{ConsoleError, ConsoleIdentity, SessionToken, SessionVerdict};

use super::AppState;
use crate::ops::ConsoleOperations;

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
