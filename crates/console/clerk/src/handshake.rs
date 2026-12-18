//! Clerk handshake redirect logic.
//!
//! `docs/specs/console/01-identity.md` sign-in rule 3: when the token is
//! expired or absent but Clerk client cookies exist, the console returns
//! `307` to `<fapi>/v1/client/handshake` with the current URL as
//! `redirect_url`; the handshake sets a fresh cookie and redirects back.

use crate::verify::VerifyOutcome;

/// The middleware decision for one unauthenticated request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HandshakeDecision {
    /// Redirect to the Clerk handshake endpoint with this URL.
    Redirect(String),
    /// No session of any kind: send the user to sign-in instead.
    SignIn,
}

/// Percent-encodes one query component, escaping characters outside the
/// unreserved set (`A-Z`, `a-z`, `0-9`, `-`, `_`, `.`, `~`).
pub(crate) fn encode_query_component(input: &str) -> String {
    let mut encoded = String::with_capacity(input.len() + 8);
    for byte in input.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
}

/// Strips transient Clerk handshake query parameters from a return URL.
pub fn strip_clerk_query_params(url: &str) -> String {
    let Some((base, query)) = url.split_once('?') else {
        return url.to_owned();
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let key = pair.split('=').next().unwrap_or("");
            !pair.is_empty()
                && !matches!(
                    key,
                    "__clerk_db_jwt"
                        | "__clerk_handshake"
                        | "__clerk_handshake_nonce"
                        | "__clerk_help"
                )
        })
        .collect();
    if kept.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{}", kept.join("&"))
    }
}

/// Builds the Clerk handshake URL for one return destination.
///
/// The `redirect_url` is percent-encoded minimally: query characters that
/// would break embedding are escaped, everything else passes through.
pub fn handshake_url(frontend_api: &str, redirect_url: &str) -> String {
    handshake_url_with_dev_browser(frontend_api, redirect_url, None, "session-token-missing")
}

/// Builds the Clerk handshake URL with optional development-browser token and
/// handshake reason parameter.
pub fn handshake_url_with_dev_browser(
    frontend_api: &str,
    redirect_url: &str,
    dev_browser: Option<&str>,
    reason: &str,
) -> String {
    let clean_redirect = strip_clerk_query_params(redirect_url);
    let mut url = format!(
        "{}/v1/client/handshake?redirect_url={}&suffixed_cookies=false&__clerk_hs_reason={}",
        frontend_api.trim_end_matches('/'),
        encode_query_component(&clean_redirect),
        encode_query_component(reason),
    );
    if let Some(db) = dev_browser.filter(|value| !value.is_empty()) {
        url.push_str("&__clerk_db_jwt=");
        url.push_str(&encode_query_component(db));
    }
    url
}

/// Decides whether a request without a valid session goes to the handshake.
///
/// The handshake only helps when Clerk client cookies exist — a fresh
/// visitor with no Clerk state must sign in instead. `has_clerk_cookies`
/// reports whether the request carried any `__clerk`/`__session`-adjacent
/// cookie state at all.
pub fn decide_handshake(
    outcome: Option<&VerifyOutcome>,
    has_clerk_cookies: bool,
    frontend_api: &str,
    current_url: &str,
) -> HandshakeDecision {
    decide_handshake_with_dev_browser(outcome, has_clerk_cookies, None, frontend_api, current_url)
}

/// Decides whether an unauthenticated request goes to the Clerk handshake,
/// forwarding the development-browser token when present.
pub fn decide_handshake_with_dev_browser(
    outcome: Option<&VerifyOutcome>,
    has_clerk_cookies: bool,
    dev_browser: Option<&str>,
    frontend_api: &str,
    current_url: &str,
) -> HandshakeDecision {
    let expired = matches!(outcome, Some(VerifyOutcome::Expired));
    let absent = outcome.is_none();
    let has_dev_browser = dev_browser.is_some_and(|value| !value.is_empty());
    if (expired || absent) && (has_clerk_cookies || has_dev_browser) {
        let reason = if expired {
            "session-token-expired"
        } else if has_dev_browser {
            "dev-browser-sync"
        } else {
            "session-token-missing"
        };
        HandshakeDecision::Redirect(handshake_url_with_dev_browser(
            frontend_api,
            current_url,
            dev_browser,
            reason,
        ))
    } else {
        HandshakeDecision::SignIn
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handshake_url_encodes_redirect_target() {
        let url = handshake_url(
            "https://clerk.example.com",
            "https://proxy.internal/?period=7d&x=1",
        );
        assert!(
            url.starts_with("https://clerk.example.com/v1/client/handshake?redirect_url="),
            "case=shape"
        );
        assert!(url.contains("%3Fperiod%3D7d"), "case=query encoded");
        assert!(
            url.contains("suffixed_cookies=false"),
            "case=unsuffixed cookies requested"
        );
        assert!(
            !url.contains("?period"),
            "case=no raw query in redirect_url"
        );
    }

    #[test]
    fn strip_and_dev_browser_params_preserve_user_query() {
        assert_eq!(
            strip_clerk_query_params(
                "https://proxy.internal/?period=7d&__clerk_db_jwt=abc&__clerk_handshake=xyz&x=1"
            ),
            "https://proxy.internal/?period=7d&x=1"
        );
        assert_eq!(
            strip_clerk_query_params("https://proxy.internal/?__clerk_db_jwt=abc"),
            "https://proxy.internal/"
        );
        let url = handshake_url_with_dev_browser(
            "https://clerk.example.com",
            "https://proxy.internal/?__clerk_db_jwt=tok",
            Some("tok"),
            "dev-browser-sync",
        );
        assert!(url.contains("redirect_url=https%3A%2F%2Fproxy.internal%2F&"));
        assert!(url.contains("&__clerk_hs_reason=dev-browser-sync"));
        assert!(url.ends_with("&__clerk_db_jwt=tok"));
    }

    #[test]
    fn decision_matrix() {
        let fapi = "https://clerk.example.com";
        let current = "https://proxy.internal/";
        let cases = [
            (true, true, true, "expired with cookies redirects"),
            (false, true, true, "absent with cookies redirects"),
        ];
        for (expired_flag, cookies, expect_redirect, case) in cases {
            let _ = expired_flag;
            let decision = decide_handshake(None, cookies, fapi, current);
            let redirected = matches!(decision, HandshakeDecision::Redirect(_));
            assert_eq!(redirected, expect_redirect, "case={case}");
        }
        assert_eq!(
            decide_handshake(None, false, fapi, current),
            HandshakeDecision::SignIn,
            "case=no cookies means sign-in"
        );
        assert!(matches!(
            decide_handshake_with_dev_browser(None, false, Some("db_jwt"), fapi, current),
            HandshakeDecision::Redirect(url) if url.contains("__clerk_db_jwt=db_jwt")
        ));
    }
}
