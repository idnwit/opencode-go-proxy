//! Session verification, provider sign-in redirects, and identity provisioning.
//!
//! The identity port reads browser state and decides; this module only maps
//! its answers onto HTTP responses.

use axum::http::header::{CACHE_CONTROL, HeaderValue, LOCATION, SET_COOKIE};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use ocp_console_usecases::{
    BrowserRequest, CompletedSignIn, ConsoleError, ConsoleIdentity, RejectedSession, SessionToken,
    SessionVerdict, SignInStep,
};

use super::AppState;
use crate::ops::ConsoleOperations;

const SIGN_IN_PATH: &str = "/sign-in";

/// Captures what the identity port may read from one request.
///
/// The return destination keeps the query string: dashboard and history state
/// lives in the URL (`04-usage-views.md` rule 6), so dropping it would
/// silently reset shareable views after a sign-in roundtrip.
fn browser_request(headers: &HeaderMap, uri: &Uri, public_base_url: &str) -> BrowserRequest {
    let cookies = headers
        .get_all("cookie")
        .iter()
        .filter_map(|raw| raw.to_str().ok())
        .map(str::to_owned)
        .collect();
    let path = uri
        .path_and_query()
        .map_or_else(|| uri.path(), axum::http::uri::PathAndQuery::as_str);
    BrowserRequest::new(
        cookies,
        uri.query().map(str::to_owned),
        format!("{public_base_url}{path}"),
    )
}

/// Authenticates one request, or produces the redirect response to send.
///
/// A returning provider callback is verified and converted into `Set-Cookie`
/// headers before redirecting back. An absent or expired session that the
/// provider can refresh redirects `307` to it
/// (`docs/specs/console/01-identity.md` sign-in rule 3); anything else
/// unauthenticated goes to `/sign-in`. Token-auth is never accepted on console
/// routes (`03-member-tokens.md` invariant): only the provider session is
/// inspected.
pub(crate) async fn authenticate<B: ConsoleOperations>(
    state: &AppState<B>,
    headers: &HeaderMap,
    uri: &Uri,
) -> Result<ConsoleIdentity, Response> {
    let request = browser_request(headers, uri, state.config.public_base_url());
    if let Some(outcome) = state.ops.complete_sign_in(&request).await {
        return Err(callback_response(uri, outcome));
    }
    let mut rejected = None;
    if let Some(token) = state.ops.session_token(&request) {
        match verify_session(state, uri, token).await? {
            SessionVerdict::Valid(identity) => {
                return provision_identity(state, uri, identity).await;
            }
            SessionVerdict::Expired => rejected = Some(RejectedSession::Expired),
            SessionVerdict::Invalid => {
                tracing::info!(path = %uri.path(), "console auth: session token invalid");
                rejected = Some(RejectedSession::Invalid);
            }
        }
    }
    let step = state.ops.next_sign_in_step(&request, rejected);
    Err(unauthenticated_redirect(uri, step))
}

/// Verifies one session token through the operations port, mapping backend
/// failure to a 500 response.
async fn verify_session<B: ConsoleOperations>(
    state: &AppState<B>,
    uri: &Uri,
    token: SessionToken,
) -> Result<SessionVerdict, Response> {
    state.ops.verify(token).await.map_err(|_| {
        tracing::warn!(path = %uri.path(), "console auth: session verify failed");
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    })
}

fn unauthenticated_redirect(uri: &Uri, step: SignInStep) -> Response {
    match step {
        SignInStep::Redirect(url) => {
            tracing::info!(
                path = %uri.path(),
                "console auth: redirecting to the identity provider"
            );
            (
                StatusCode::TEMPORARY_REDIRECT,
                [(LOCATION, url), (CACHE_CONTROL, "no-store".to_owned())],
            )
                .into_response()
        }
        SignInStep::SignIn => {
            tracing::info!(path = %uri.path(), "console auth: redirecting to sign-in");
            Redirect::to(SIGN_IN_PATH).into_response()
        }
    }
}

/// Maps a returning sign-in callback onto its redirect, emitting every
/// `Set-Cookie` directive the provider issued.
fn callback_response(uri: &Uri, outcome: Result<CompletedSignIn, ConsoleError>) -> Response {
    let Ok(completed) = outcome else {
        tracing::warn!(path = %uri.path(), "console auth: sign-in callback verification failed");
        return see_other(SIGN_IN_PATH);
    };
    tracing::info!(
        path = %uri.path(),
        directive_count = completed.set_cookies().len(),
        has_session = completed.return_to().is_some(),
        "console auth: resolved sign-in callback"
    );
    let mut response = see_other(completed.return_to().unwrap_or(SIGN_IN_PATH));
    for directive in completed.set_cookies() {
        if let Ok(value) = HeaderValue::from_str(directive) {
            response.headers_mut().append(SET_COOKIE, value);
        }
    }
    response
}

fn see_other(target: &str) -> Response {
    (
        StatusCode::SEE_OTHER,
        [(LOCATION, target), (CACHE_CONTROL, "no-store")],
    )
        .into_response()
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
