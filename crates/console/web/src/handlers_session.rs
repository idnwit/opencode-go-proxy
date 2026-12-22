//! Sign-in page and sign-out handlers.

use axum::extract::State;
use axum::http::{HeaderMap, Uri};
use axum::response::{Html, Response};

use crate::ops::ConsoleOperations;
use crate::routes::{Shared, authenticate, redirect_or_hx};
use crate::shell;

pub(crate) async fn sign_in_page<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
) -> Html<String> {
    Html(shell::sign_in_page(
        state.config.sign_in_url(),
        state.config.dev_auth(),
    ))
}

pub(crate) async fn logout<B: ConsoleOperations>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if let Ok(identity) = authenticate(&state, &headers, &uri).await {
        // Best-effort backend revocation; failure still clears the cookie
        // because token lifetime is bounded to ~60 seconds regardless.
        if let Err(error) = state
            .ops
            .revoke_session(identity.session_id().to_owned())
            .await
        {
            tracing::warn!(
                code = error.code(),
                "console: session revocation failed on sign-out"
            );
        }
    }
    let mut response = redirect_or_hx(&headers, "/sign-in");
    for name in state.ops.session_cookie_names() {
        let value = format!("{name}=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Lax");
        if let Ok(value) = axum::http::HeaderValue::from_str(&value) {
            response
                .headers_mut()
                .append(axum::http::header::SET_COOKIE, value);
        }
    }
    response
}
