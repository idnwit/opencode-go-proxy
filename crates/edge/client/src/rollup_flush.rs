//! Exactly-once accounting for usage rollup delivery.
//!
//! The console dedupes rollups on their batch id
//! (`docs/specs/core/04-metering.md` aggregation rule 2), and a failed post
//! may already be committed there. A batch therefore keeps its id until the
//! console acknowledges it: folding it back into fresh counters would send
//! committed usage again under an id the console has never seen.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ocp_internal_api::UsageRollupRequest;

use crate::client::InternalClient;
use crate::report::{REPORT_MAX_ATTEMPTS, REPORT_RETRY_BACKOFF_MS, UsageRollupAccumulator};

/// Delivers accumulated usage rollups, one unacknowledged batch at a time.
///
/// The flush loop owns the flusher, so the pending slot needs no lock. New
/// records keep accumulating while a batch waits for its resend.
pub struct UsageRollupFlusher {
    client: InternalClient,
    accumulator: Arc<UsageRollupAccumulator>,
    pending: Option<UsageRollupRequest>,
}

impl UsageRollupFlusher {
    /// Creates the flusher draining one accumulator.
    pub fn new(client: InternalClient, accumulator: Arc<UsageRollupAccumulator>) -> Self {
        Self {
            client,
            accumulator,
            pending: None,
        }
    }

    /// Resends the unacknowledged batch first, then drains and sends what
    /// accumulated since. Returns whether everything was acknowledged.
    ///
    /// Cancel-safe: a batch leaves the pending slot only once acknowledged.
    pub async fn flush(&mut self) -> bool {
        if !self.deliver_pending().await {
            return false;
        }
        self.pending = self.accumulator.drain_batch(next_batch_id());
        self.deliver_pending().await
    }

    /// Delivers the pending batch, if any, with bounded retry.
    async fn deliver_pending(&mut self) -> bool {
        let Some(request) = &self.pending else {
            return true;
        };
        for attempt in 1..=REPORT_MAX_ATTEMPTS {
            let Err(error) = self.client.rollup(request).await else {
                self.pending = None;
                return true;
            };
            tracing::info!(
                code = error.code(),
                attempt,
                batch_id = request.batch_id(),
                "usage rollup delivery failed"
            );
            if attempt < REPORT_MAX_ATTEMPTS {
                tokio::time::sleep(Duration::from_millis(REPORT_RETRY_BACKOFF_MS)).await;
            }
        }
        tracing::warn!(
            batch_id = request.batch_id(),
            entries = request.entries().len(),
            "usage rollup unacknowledged after retries; batch kept for resend"
        );
        false
    }
}

/// Mints a batch id unique across flushes and proxy restarts.
fn next_batch_id() -> String {
    static BATCH_SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = BATCH_SEQ.fetch_add(1, Ordering::Relaxed);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    format!("rollup-{now_ms}-{seq}")
}
