//! Clerk browser state: which cookies and query parameters mean what.
//!
//! `docs/specs/console/01-identity.md` sign-in rules 2 to 4. The transport
//! passes whole requests in; every Clerk name stays in this crate.

use ocp_console_usecases::{
    BrowserRequest, CompletedSignIn, RejectedSession, SessionToken, SignInStep,
};

use crate::handshake::{decide_handshake_with_dev_browser, strip_clerk_query_params};

const SESSION: &str = "__session";
const CLIENT_UAT: &str = "__client_uat";
const DEV_BROWSER: &str = "__clerk_db_jwt";
const HANDSHAKE: &str = "__clerk_handshake";

/// Clerk cookie names the console clears on sign-out.
///
/// `docs/specs/console/01-identity.md` sign-out rule 1 names `__session`;
/// the client-state cookies are cleared alongside it so a later handshake
/// cannot resurrect stale Clerk state.
pub(crate) const COOKIES: &[&str] = &[SESSION, CLIENT_UAT, DEV_BROWSER];

/// Returns the presented session token.
pub(crate) fn session_token(request: &BrowserRequest) -> Option<SessionToken> {
    request
        .cookie(SESSION)
        .map(|value| SessionToken::new(value.to_owned()))
}

/// Returns whether the request carries active Clerk client state cookies.
///
/// When `__client_uat=0` and no `__session` exists, Clerk marks the browser as
/// signed out; ignoring `__clerk_db_jwt` in that state avoids an infinite
/// handshake loop.
fn has_clerk_cookies(request: &BrowserRequest) -> bool {
    let has_session = request.cookie(SESSION).is_some();
    let client_uat = request.cookie(CLIENT_UAT);
    if client_uat == Some("0") && !has_session {
        return false;
    }
    has_session
        || client_uat.is_some_and(|value| value != "0")
        || request.cookie(DEV_BROWSER).is_some()
}

/// Decides between the Clerk handshake and the sign-in page.
pub(crate) fn next_sign_in_step(
    request: &BrowserRequest,
    rejected: Option<RejectedSession>,
    frontend_api: &str,
) -> SignInStep {
    let dev_browser_query = request.query_param(DEV_BROWSER);
    let active = has_clerk_cookies(request) || dev_browser_query.is_some();
    let dev_browser = dev_browser_query
        .or_else(|| request.cookie(DEV_BROWSER))
        .filter(|_| active);
    decide_handshake_with_dev_browser(rejected, active, dev_browser, frontend_api, request.url())
}

/// A returning handshake token and where it came from.
pub(crate) struct HandshakeCallback<'a> {
    pub(crate) token: &'a str,
    from_cookie: bool,
}

/// Returns the handshake token a Clerk callback carries; the query wins.
pub(crate) fn handshake_callback(request: &BrowserRequest) -> Option<HandshakeCallback<'_>> {
    if let Some(token) = request.query_param(HANDSHAKE) {
        return Some(HandshakeCallback {
            token,
            from_cookie: false,
        });
    }
    request.cookie(HANDSHAKE).map(|token| HandshakeCallback {
        token,
        from_cookie: true,
    })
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

/// Completes a verified handshake: a cookie-sourced token is cleared
/// explicitly when Clerk's directives do not already clear it.
pub(crate) fn complete_handshake(
    callback: &HandshakeCallback<'_>,
    url: &str,
    mut directives: Vec<String>,
) -> CompletedSignIn {
    let return_to = directives_carry_session(&directives).then(|| strip_clerk_query_params(url));
    let clears = directives
        .iter()
        .any(|directive| directive.starts_with("__clerk_handshake="));
    if callback.from_cookie && !clears {
        directives.push("__clerk_handshake=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax".to_owned());
    }
    CompletedSignIn::new(directives, return_to)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAPI: &str = "https://clerk.example.com";

    fn request(path: &str, cookies: &[&str]) -> BrowserRequest {
        BrowserRequest::new(
            cookies.iter().map(|header| (*header).to_owned()).collect(),
            path.split_once('?').map(|(_, query)| query.to_owned()),
            format!("http://localhost:3000{path}"),
        )
    }

    fn step(path: &str, cookies: &[&str], rejected: Option<RejectedSession>) -> SignInStep {
        next_sign_in_step(&request(path, cookies), rejected, FAPI)
    }

    fn redirect(step: SignInStep) -> String {
        match step {
            SignInStep::Redirect(url) => url,
            SignInStep::SignIn => panic!("expected a handshake redirect"),
        }
    }

    #[test]
    fn next_step_matrix() {
        use RejectedSession::{Expired, Invalid};
        let cases: [(&str, &[&str], Option<RejectedSession>, bool); 9] = [
            ("no state", &[], None, false),
            ("client uat", &["__client_uat=12345"], None, true),
            ("dev browser cookie", &["__clerk_db_jwt=tok"], None, true),
            ("signed out", &["__client_uat=0"], None, false),
            (
                "signed out ignores dev browser",
                &["__client_uat=0; __clerk_db_jwt=tok"],
                None,
                false,
            ),
            ("expired session", &["__session=t"], Some(Expired), true),
            (
                "expired session beats uat zero",
                &["__client_uat=0", "__session=t"],
                Some(Expired),
                true,
            ),
            ("invalid session", &["__session=t"], Some(Invalid), false),
            ("empty session", &["__session="], None, false),
        ];
        for (case, cookies, rejected, redirects) in cases {
            let decided = step("/", cookies, rejected);
            assert_eq!(
                matches!(decided, SignInStep::Redirect(_)),
                redirects,
                "case={case}"
            );
        }
    }

    #[test]
    fn dev_browser_token_rides_the_redirect_only_with_active_state() {
        let from_query = redirect(step("/?__clerk_db_jwt=q", &["__clerk_db_jwt=c"], None));
        assert!(from_query.ends_with("__clerk_db_jwt=q"), "case=query wins");
        let from_cookie = redirect(step("/", &["__clerk_db_jwt=c"], None));
        assert!(from_cookie.ends_with("__clerk_db_jwt=c"), "case=cookie");
        let signed_out = redirect(step(
            "/?__clerk_db_jwt=q",
            &["__client_uat=0; __clerk_db_jwt=c"],
            None,
        ));
        assert!(signed_out.ends_with("__clerk_db_jwt=q"), "case=signed out");
    }

    #[test]
    fn handshake_completion_cleans_url_and_clears_the_cookie_source() {
        let session = "__session=abc; Path=/";
        let clear = "__clerk_handshake=; Path=/; Max-Age=0; HttpOnly; SameSite=Lax";
        let own_clear = "__clerk_handshake=; Path=/; Max-Age=0";
        let home = Some("http://localhost:3000/");
        type Case<'a> = (
            &'a str,
            &'a str,
            &'a [&'a str],
            &'a [&'a str],
            &'a [&'a str],
            Option<&'a str>,
        );
        let cases: [Case<'_>; 5] = [
            (
                "query",
                "/?__clerk_handshake=v",
                &[],
                &[session],
                &[session],
                home,
            ),
            (
                "cookie source is cleared",
                "/",
                &["__clerk_handshake=v"],
                &[session],
                &[session, clear],
                home,
            ),
            (
                "clerk already clears",
                "/",
                &["__clerk_handshake=v"],
                &[session, own_clear],
                &[session, own_clear],
                home,
            ),
            (
                "query wins over cookie",
                "/?period=7d&__clerk_handshake=v",
                &["__clerk_handshake=w"],
                &[session],
                &[session],
                Some("http://localhost:3000/?period=7d"),
            ),
            (
                "no session issued",
                "/?__clerk_handshake=v",
                &[],
                &["__session=; Path=/"],
                &["__session=; Path=/"],
                None,
            ),
        ];
        for (case, path, cookies, directives, want_cookies, want_return) in cases {
            let request = request(path, cookies);
            let callback = handshake_callback(&request).expect("callback");
            assert_eq!(callback.token, "v", "case={case}");
            let directives = directives.iter().map(|d| (*d).to_owned()).collect();
            let done = complete_handshake(&callback, request.url(), directives);
            assert_eq!(done.set_cookies(), want_cookies, "case={case}");
            assert_eq!(done.return_to(), want_return, "case={case}");
        }
        assert!(handshake_callback(&request("/", &[])).is_none());
    }
}
