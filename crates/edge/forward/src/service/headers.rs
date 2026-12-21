//! Response header shaping shared by the forwarding service and failover.

use ocp_edge_api::DownstreamHeader;
use ocp_upstream_contract::UpstreamResponseHead;

pub(crate) fn is_sse(head: &UpstreamResponseHead) -> bool {
    head.headers().iter().any(|h| {
        h.name().eq_ignore_ascii_case("content-type")
            && h.value()
                .to_ascii_lowercase()
                .starts_with("text/event-stream")
    })
}

/// Drops hop-by-hop and transport-managed headers; everything else passes
/// through unchanged. RFC 7230 §6.1: the static hop-by-hop list plus any
/// header the upstream nominated in its `Connection` header. `content-length`
/// is transport-managed — the downstream leg recomputes it for streaming
/// bodies — so it is stripped beyond the RFC list.
pub(crate) fn downstream_headers(head: &UpstreamResponseHead) -> Vec<DownstreamHeader> {
    let nominated = ocp_edge_api::hop::connection_nominations(
        head.headers()
            .iter()
            .filter(|h| h.name().eq_ignore_ascii_case("connection"))
            .map(|h| h.value()),
    );
    head.headers()
        .iter()
        .filter(|h| {
            !ocp_edge_api::hop::is_stripped(h.name(), &nominated)
                && !h.name().eq_ignore_ascii_case("content-length")
        })
        .map(|h| DownstreamHeader::new(h.name().to_owned(), h.value().to_owned()))
        .collect()
}
