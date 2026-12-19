//! One upstream attempt: open, classify, and probe the first byte.
//!
//! Failover happens only while zero bytes have gone downstream
//! (docs/specs/core/02-key-pool.md failover rule 1). Because response heads
//! commit downstream status as soon as the exchange is handed out, every
//! failover decision is made inside the probe: error statuses classify before
//! any body byte, and for success heads the first chunk is read eagerly so a
//! stream that dies before its first byte still fails over.

use std::time::Duration;

use ocp_kernel_keypool::FailureKind;
use ocp_upstream_contract::{
    UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange, UpstreamRequest,
    UpstreamResponseHead,
};

/// Deadline for opening an upstream exchange and reading its first byte.
///
/// docs/specs/core/02-key-pool.md failover rule 1 assumes failures surface
/// before the first downstream byte; a stalled upstream that neither errors
/// nor produces a byte would otherwise hang the request forever and failover
/// would never trigger. Timed-out attempts classify as network failures, the
/// same as an unreachable upstream. `TBD:` surface in operator configuration
/// once the config spec addresses timeouts.
pub(crate) const FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(30);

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

/// Opens one upstream exchange and probes it far enough to decide failover,
/// bounded by [`FIRST_BYTE_TIMEOUT`].
///
/// `allow_failover` is false on the final permitted attempt: the last error
/// then passes through unchanged whenever the client surfaces it as a live
/// exchange (docs/specs/core/02-key-pool.md failover rule 4). A timed-out
/// attempt is network-class: it fails over while attempts remain and becomes
/// the terminal network failure on the last one.
pub(crate) async fn probe<U>(
    client: &U,
    request: UpstreamRequest,
    credential: &UpstreamCredential,
    allow_failover: bool,
) -> Probe<U::Exchange>
where
    U: UpstreamClient,
{
    let probed = tokio::time::timeout(
        FIRST_BYTE_TIMEOUT,
        probe_inner(client, request, credential, allow_failover),
    )
    .await;
    match probed {
        Ok(probe) => probe,
        Err(_elapsed) => {
            tracing::info!(
                timeout_ms = FIRST_BYTE_TIMEOUT.as_millis() as u64,
                "upstream attempt exceeded the first-byte deadline"
            );
            if allow_failover {
                Probe::Retryable(FailureKind::Network)
            } else {
                Probe::FinalFailure(FailureKind::Network)
            }
        }
    }
}

/// The unbounded probe sequence; the caller applies the first-byte deadline
/// so a stalled connect or a stalled stream both count against it.
async fn probe_inner<U>(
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
        Err(error) => return error_probe(failure_kind(&error), allow_failover),
    };
    if let Some(kind) = failover_status(head.status()) {
        if !allow_failover {
            // Final attempt: the error response passes through byte-identical.
            return Probe::Live(head, exchange, None);
        }
        // Zero body bytes consumed: dropping the exchange never streams
        // bytes from two keys into one response.
        drop(exchange);
        return Probe::Retryable(kind);
    }
    if head.status() >= 400 {
        // Non-failover client errors pass through unchanged.
        return Probe::Live(head, exchange, None);
    }
    match exchange.next_chunk().await {
        Ok(first) => Probe::Live(head, exchange, first),
        Err(error) => error_probe(failure_kind(&error), allow_failover),
    }
}

/// Classifies one attempt error as retryable while failover attempts remain,
/// final on the last permitted attempt.
fn error_probe<E>(kind: FailureKind, allow_failover: bool) -> Probe<E> {
    if allow_failover {
        Probe::Retryable(kind)
    } else {
        Probe::FinalFailure(kind)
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
