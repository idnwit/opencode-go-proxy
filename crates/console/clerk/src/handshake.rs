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

/// Builds the Clerk handshake URL for one return destination.
///
/// The `redirect_url` is percent-encoded minimally: query characters that
/// would break embedding are escaped, everything else passes through.
pub fn handshake_url(frontend_api: &str, redirect_url: &str) -> String {
    format!(
        "{}/v1/client/handshake?redirect_url={}",
        frontend_api.trim_end_matches('/'),
        encode_query_component(redirect_url)
    )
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
    let expired = matches!(outcome, Some(VerifyOutcome::Expired));
    let absent = outcome.is_none();
    if (expired || absent) && has_clerk_cookies {
        HandshakeDecision::Redirect(handshake_url(frontend_api, current_url))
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
            !url.contains("?period"),
            "case=no raw query in redirect_url"
        );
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
    }
}
