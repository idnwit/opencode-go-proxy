//! Pure configuration-shape validation helpers.

use url::Url;

pub(crate) fn valid_bind(value: &str) -> bool {
    value.parse::<std::net::SocketAddr>().is_ok()
}

/// Accepts exactly the upstream-key credentials the pool store and pool page
/// admit.
pub(crate) fn valid_upstream_key(secret: &str) -> bool {
    secret.strip_prefix("oc_sk_").is_some_and(|body| {
        body.len() >= 16
            && body
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    })
}

/// The public console origin enters Clerk handshake redirect URLs.
/// Validation is structural only: transport security is the deployer's
/// concern (TLS termination, private networks), not config enforcement.
pub(crate) fn valid_public_url(value: &str) -> bool {
    parse_clean_http_url(value).is_some()
}

/// Clerk-hosted sign-in URLs may carry redirect query parameters, unlike API
/// base URLs. Validation is structural only: transport security is the
/// deployer's concern, not config enforcement.
pub(crate) fn valid_sign_in_url(value: &str) -> bool {
    let url = Url::parse(value).ok();
    let Some(url) = url else {
        return false;
    };
    matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some()
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none()
}

/// Service URLs are structurally validated only: transport security is the
/// deployer's concern (TLS termination, private networks), not config
/// enforcement.
pub(crate) fn valid_service_url(value: &str) -> bool {
    parse_clean_http_url(value).is_some()
}

fn parse_clean_http_url(value: &str) -> Option<Url> {
    let url = Url::parse(value).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    Some(url)
}
