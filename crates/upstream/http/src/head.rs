use ocp_upstream_contract::{UpstreamHeader, UpstreamResponseHead};

/// Hop-by-hop headers stripped from upstream response heads before they enter
/// the proxy; forwarding them downstream would corrupt the downstream hop.
/// `connection`-nominated headers are stripped additionally per response.
const HOP_BY_HOP_HEADERS: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Collects the lowercased header names nominated by `connection` headers.
///
/// RFC 9110 section 7.6.1: senders may nominate additional hop-by-hop header
/// fields in the `connection` header value, and proxies must strip those
/// fields before forwarding.
fn connection_nominated_headers(response: &reqwest::Response) -> Vec<String> {
    response
        .headers()
        .get_all("connection")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|text| text.split(','))
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect()
}

/// Builds the contract response head, stripping hop-by-hop headers.
pub fn response_head(response: &reqwest::Response) -> UpstreamResponseHead {
    let nominated = connection_nominated_headers(response);
    let headers = response
        .headers()
        .iter()
        .filter(|(name, _)| {
            let lower = name.as_str().to_ascii_lowercase();
            !HOP_BY_HOP_HEADERS.contains(&lower.as_str()) && !nominated.contains(&lower)
        })
        .map(|(name, value)| {
            UpstreamHeader::new(
                name.as_str().to_string(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect();
    UpstreamResponseHead::new(response.status().as_u16(), headers)
}
