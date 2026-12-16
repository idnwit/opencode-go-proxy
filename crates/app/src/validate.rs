//! Pure configuration-shape validation helpers.

use std::net::IpAddr;

use url::Url;

pub(crate) fn valid_bind(value: &str) -> bool {
    value.parse::<std::net::SocketAddr>().is_ok()
}

/// Mirrors the admin boundary's upstream-key shape so boot-time config rejects
/// exactly the credentials the machine-admin API would reject later.
pub(crate) fn valid_upstream_key(secret: &str) -> bool {
    secret.strip_prefix("oc_sk_").is_some_and(|body| {
        body.len() >= 16
            && body
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    })
}

/// The public console origin enters Clerk handshake redirect URLs, so it
/// follows the same transport rule as service URLs: HTTPS everywhere except
/// loopback development and test fixtures.
pub(crate) fn valid_public_url(value: &str) -> bool {
    let Some(url) = parse_clean_http_url(value) else {
        return false;
    };
    if url.scheme() == "https" {
        return true;
    }
    url.host_str().is_some_and(loopback_host)
}

/// Clerk-hosted sign-in URLs may carry redirect query parameters, unlike API
/// base URLs. They still require HTTPS outside loopback test fixtures.
pub(crate) fn valid_sign_in_url(value: &str) -> bool {
    let url = Url::parse(value).ok();
    let Some(url) = url else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https")
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    url.scheme() == "https" || url.host_str().is_some_and(loopback_host)
}

/// Service URLs are HTTPS except on loopback, where in-process fake upstreams
/// and Clerk fixtures are allowed by downstream adapter contracts.
pub(crate) fn valid_service_url(value: &str) -> bool {
    let Some(url) = parse_clean_http_url(value) else {
        return false;
    };
    if url.scheme() == "https" {
        return true;
    }
    url.host_str().is_some_and(loopback_host)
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

fn loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}
