use std::time::Duration;

use ocp_upstream_contract::{UpstreamCredential, UpstreamError, UpstreamHeader, UpstreamRequest};
use reqwest::header::{ACCEPT_ENCODING, HeaderMap, HeaderName, HeaderValue, USER_AGENT};

use crate::error::classify_transport_error;

/// Connect timeout for upstream TCP/TLS setup. No provider spec value exists;
/// network-class failures feed the 60-second key cooldown of
/// docs/specs/core/02-key-pool.md, so this stays short.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Builds the rustls client every adapter uses.
///
/// It sets no total timeout: response streams are long-lived.
pub fn build_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .use_rustls_tls()
        .build()
}

/// Joins a base URL and a downstream path, mapping the path without its query.
pub fn endpoint_url(base_url: &str, path: &str, map_path: fn(&str) -> &str) -> String {
    match path.split_once('?') {
        Some((path, query)) => format!("{base_url}{}?{query}", map_path(path)),
        None => format!("{base_url}{}", map_path(path)),
    }
}

/// Chains the downstream user agent behind the proxy's own prefix.
pub fn chained_user_agent(prefix: &str, request: &UpstreamRequest) -> String {
    if request.user_agent().is_empty() {
        prefix.to_owned()
    } else {
        format!("{prefix} {}", request.user_agent())
    }
}

/// Copies pass-through headers, dropping every lowercase name in `managed`.
pub fn pass_through_headers(
    headers: &[UpstreamHeader],
    managed: &[&str],
) -> Result<HeaderMap, UpstreamError> {
    let mut map = HeaderMap::new();
    for header in headers {
        if managed.contains(&header.name().to_ascii_lowercase().as_str()) {
            continue;
        }
        let name =
            HeaderName::try_from(header.name()).map_err(|_| UpstreamError::MalformedResponse)?;
        let value =
            HeaderValue::from_str(header.value()).map_err(|_| UpstreamError::MalformedResponse)?;
        map.append(name, value);
    }
    Ok(map)
}

/// Builds the `Authorization` value; an unencodable key is an invalid credential.
pub fn bearer_value(credential: &UpstreamCredential) -> Result<HeaderValue, UpstreamError> {
    HeaderValue::from_str(&format!("Bearer {}", credential.expose()))
        .map_err(|_| UpstreamError::InvalidCredential)
}

/// Sets the headers every adapter manages: user agent and `identity` encoding.
///
/// Nothing on this path decompresses, and usage metering reads the body as it
/// passes, so the client's own encoding preference never applies.
pub fn finish_headers(map: &mut HeaderMap, user_agent: &str) -> Result<(), UpstreamError> {
    let agent = HeaderValue::from_str(user_agent).map_err(|_| UpstreamError::MalformedResponse)?;
    map.insert(USER_AGENT, agent);
    // `insert` replaces any pass-through value.
    map.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    Ok(())
}

/// Sends one request, classifying a transport failure.
pub async fn send(builder: reqwest::RequestBuilder) -> Result<reqwest::Response, UpstreamError> {
    builder
        .send()
        .await
        .map_err(|error| classify_transport_error(&error))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(name: &str, value: &str) -> UpstreamHeader {
        UpstreamHeader::new(name.to_owned(), value.to_owned())
    }

    #[test]
    fn endpoint_maps_the_path_and_keeps_the_query() {
        fn map(path: &str) -> &str {
            path.strip_prefix("/openai").unwrap_or(path)
        }
        for (path, want) in [
            ("/openai/v1/x", "http://h/v1/x"),
            ("/openai/v1/x?a=1?b", "http://h/v1/x?a=1?b"),
            ("/other", "http://h/other"),
        ] {
            assert_eq!(endpoint_url("http://h", path, map), want, "case={path}");
        }
    }

    #[test]
    fn managed_headers_drop_and_repeated_headers_survive() {
        let headers = [
            header("Authorization", "Bearer downstream"),
            header("x-tag", "a"),
            header("X-Tag", "b"),
        ];
        let map = pass_through_headers(&headers, &["authorization"]).expect("valid headers");
        assert!(!map.contains_key("authorization"), "case=managed");
        assert_eq!(map.get_all("x-tag").iter().count(), 2, "case=repeated");
        let invalid = pass_through_headers(&[header("bad name", "x")], &[]);
        assert_eq!(invalid.err(), Some(UpstreamError::MalformedResponse));
    }

    #[test]
    fn finished_headers_replace_the_client_preference() {
        let headers = [
            header("accept-encoding", "gzip"),
            header("accept-encoding", "br"),
        ];
        let mut map = pass_through_headers(&headers, &[]).expect("valid headers");
        finish_headers(&mut map, "ocp/1").expect("valid agent");
        let encodings: Vec<_> = map.get_all(ACCEPT_ENCODING).iter().collect();
        assert_eq!(encodings, ["identity"], "case=encoding");
        assert_eq!(map[USER_AGENT], "ocp/1", "case=agent");
    }

    #[test]
    fn unencodable_credential_is_invalid_not_malformed() {
        let credential = UpstreamCredential::new("bad\nkey".to_owned());
        assert_eq!(
            bearer_value(&credential).err(),
            Some(UpstreamError::InvalidCredential)
        );
    }
}
