//! RFC 7230 §6.1 hop-by-hop header stripping shared by both proxy legs.
//!
//! Hop-by-hop headers are meaningful only for one transport leg and must
//! never be forwarded: the static list below plus any header nominated by
//! the `Connection` header value. Transport-managed headers recomputed per
//! leg (`content-length`, `host`) are excluded at the call sites, not here,
//! because they are not hop-by-hop in the RFC sense.

/// Static hop-by-hop header names per RFC 7230 §6.1, plus the legacy
/// `proxy-connection` that clients still send to proxies (Appendix A.1.2).
const HOP_BY_HOP: [&str; 9] = [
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

/// Returns true when `name` is a statically known hop-by-hop header.
pub fn is_hop_by_hop(name: &str) -> bool {
    HOP_BY_HOP.contains(&name.to_ascii_lowercase().as_str())
}

/// Collects lowercased header names nominated by `Connection` header values.
///
/// RFC 7230 §6.1: a sender nominating a header in `Connection` marks it as
/// hop-by-hop; proxies must strip nominated headers along with the static
/// list. Multiple `Connection` headers and comma-separated tokens both
/// contribute.
pub fn connection_nominations<'a>(values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    values
        .into_iter()
        .flat_map(|value| value.split(','))
        .map(|token| token.trim().to_ascii_lowercase())
        .filter(|token| !token.is_empty())
        .collect()
}

/// Returns true when `name` must be stripped from a forwarded header set:
/// either statically hop-by-hop or nominated by the `Connection` header.
pub fn is_stripped(name: &str, nominated: &[String]) -> bool {
    let lower = name.to_ascii_lowercase();
    is_hop_by_hop(&lower) || nominated.contains(&lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_list_covers_rfc_7230_section_6_1() {
        for name in [
            "Connection",
            "Keep-Alive",
            "Proxy-Authenticate",
            "Proxy-Authorization",
            "TE",
            "Trailer",
            "Transfer-Encoding",
            "Upgrade",
        ] {
            assert!(is_hop_by_hop(name), "case={name}");
        }
        assert!(!is_hop_by_hop("content-type"));
    }

    #[test]
    fn legacy_proxy_connection_is_hop_by_hop() {
        assert!(is_hop_by_hop("Proxy-Connection"));
    }

    #[test]
    fn connection_nominations_parse_comma_tokens() {
        let nominated = connection_nominations(["x-custom, keep-alive", "X-Trace"]);
        assert_eq!(nominated, vec!["x-custom", "keep-alive", "x-trace"]);
    }

    #[test]
    fn nominated_header_is_stripped() {
        let nominated = connection_nominations(["x-secret-hop"]);
        assert!(is_stripped("X-Secret-Hop", &nominated));
        assert!(!is_stripped("content-type", &nominated));
    }
}
