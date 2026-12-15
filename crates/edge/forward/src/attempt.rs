//! One upstream attempt: open, classify, and probe the first byte.
//!
//! Failover happens only while zero bytes have gone downstream
//! (docs/specs/core/02-key-pool.md failover rule 1). Because response heads
//! commit downstream status as soon as the exchange is handed out, every
//! failover decision is made inside the probe: error statuses classify before
//! any body byte, and for success heads the first chunk is read eagerly so a
//! stream that dies before its first byte still fails over.

use ocp_kernel_keypool::FailureKind;
use ocp_upstream_contract::{
    UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange, UpstreamRequest,
    UpstreamResponseHead,
};

/// The outcome of one upstream attempt.
pub(crate) enum Probe<E> {
    /// An exchange worth streaming downstream, with an optional eagerly read
    /// first chunk.
    Live(UpstreamResponseHead, E, Option<Vec<u8>>),
    /// A pre-first-byte failure eligible for failover.
    Retryable(FailureKind),
    /// The final attempt failed inside the client adapter, which consumes
    /// error bodies: only the failure kind survives.
    FinalFailure(FailureKind),
}

/// Maps an upstream error class to a failover kind.
pub(crate) fn failure_kind(error: &UpstreamError) -> FailureKind {
    match error {
        UpstreamError::RateLimited => FailureKind::RateLimited,
        UpstreamError::ServerError => FailureKind::ServerError,
        UpstreamError::InvalidCredential => FailureKind::InvalidCredential,
        UpstreamError::Unreachable
        | UpstreamError::MalformedResponse
        | UpstreamError::Cancelled => FailureKind::Network,
    }
}

/// Failover-relevant statuses per docs/specs/core/02-key-pool.md failover
/// rules 2 and 5, for clients surfacing error statuses as live heads.
pub(crate) fn failover_status(status: u16) -> Option<FailureKind> {
    match status {
        429 => Some(FailureKind::RateLimited),
        401 | 403 => Some(FailureKind::InvalidCredential),
        500..=599 => Some(FailureKind::ServerError),
        _ => None,
    }
}

/// Opens one upstream exchange and probes it far enough to decide failover.
///
/// `allow_failover` is false on the final permitted attempt: the last error
/// then passes through unchanged whenever the client surfaces it as a live
/// exchange (docs/specs/core/02-key-pool.md failover rule 4).
pub(crate) async fn probe<U>(
    client: &U,
    request: UpstreamRequest,
    credential: &UpstreamCredential,
    allow_failover: bool,
) -> Probe<U::Exchange>
where
    U: UpstreamClient,
{
    let (head, mut exchange) = match client.open_exchange(request, credential).await {
        Ok(established) => established,
        Err(error) => {
            if allow_failover {
                return Probe::Retryable(failure_kind(&error));
            }
            return Probe::FinalFailure(failure_kind(&error));
        }
    };
    if let Some(kind) = failover_status(head.status()) {
        if allow_failover {
            // Zero body bytes consumed: dropping the exchange never streams
            // bytes from two keys into one response.
            drop(exchange);
            return Probe::Retryable(kind);
        }
        // Final attempt: the error response passes through byte-identical.
        return Probe::Live(head, exchange, None);
    }
    if head.status() >= 400 {
        // Non-failover client errors pass through unchanged.
        return Probe::Live(head, exchange, None);
    }
    match exchange.next_chunk().await {
        Ok(first) => Probe::Live(head, exchange, first),
        Err(error) => {
            if allow_failover {
                Probe::Retryable(failure_kind(&error))
            } else {
                Probe::FinalFailure(failure_kind(&error))
            }
        }
    }
}

/// The downstream status mirroring one terminal failure kind.
///
/// The structured upstream contract discards error bodies when the adapter
/// classifies them, so byte-exact pass-through is impossible on this path; the
/// synthesized response mirrors the status class and uses the upstream error
/// envelope shape. This is a documented contract gap, not a design choice.
pub(crate) fn synthesized_failure_status(kind: FailureKind) -> u16 {
    match kind {
        FailureKind::RateLimited => 429,
        FailureKind::InvalidCredential => 401,
        FailureKind::ServerError | FailureKind::Network => 502,
    }
}

/// Builds the upstream-shaped error envelope body for a synthesized failure.
pub(crate) fn synthesized_failure_body(kind: FailureKind) -> Vec<u8> {
    let class = match kind {
        FailureKind::RateLimited => "rate limited",
        FailureKind::InvalidCredential => "credential rejected",
        FailureKind::ServerError => "server error",
        FailureKind::Network => "unreachable",
    };
    format!(
        "{{\"type\":\"error\",\"error\":{{\"type\":\"UpstreamError\",\"message\":\"upstream request failed after failover: {}\"}}}}",
        class
    )
    .into_bytes()
}
