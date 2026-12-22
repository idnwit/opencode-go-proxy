//! The usage-rollup flush loop of the proxy composition, including the final
//! flush at shutdown.
//!
//! `docs/specs/core/04-metering.md` aggregation rule 2: the proxy flushes
//! pre-aggregated usage on a fixed interval. Without the final flush every
//! clean restart would lose up to one interval of billed usage.

use std::pin::pin;
use std::time::Duration;

use ocp_internal_client::UsageRollupFlusher;
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// Bound on the final flush. With the connection drain
/// ([`crate::serve::GRACEFUL_DRAIN_TIMEOUT`]) it stays inside the ten-second
/// default stop grace of container runtimes.
pub(crate) const FINAL_FLUSH_TIMEOUT: Duration = Duration::from_secs(3);

/// Handle to the running flush loop.
///
/// Dropping it leaves the loop running detached; only [`Self::shutdown`]
/// stops it.
pub(crate) struct UsageRollupLoop {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl UsageRollupLoop {
    /// Spawns the loop on the current runtime; it owns the flusher.
    pub(crate) fn spawn(flusher: UsageRollupFlusher, interval: Duration) -> Self {
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(run(flusher, interval, stopped));
        Self { stop, task }
    }

    /// Stops the interval and flushes what is left, bounded by
    /// [`FINAL_FLUSH_TIMEOUT`]. Call it after the connections drained, so
    /// their usage is part of the flush.
    pub(crate) async fn shutdown(self) {
        self.stop.send_replace(true);
        if tokio::time::timeout(FINAL_FLUSH_TIMEOUT, self.task)
            .await
            .is_err()
        {
            tracing::warn!("final usage rollup flush timed out; unflushed usage is lost");
        }
    }
}

async fn run(mut flusher: UsageRollupFlusher, interval: Duration, stop: watch::Receiver<bool>) {
    let mut stopped = pin!(stop_requested(stop));
    loop {
        // The flush is cancel-safe, so stopping mid-delivery loses nothing:
        // the final flush resends the same batch.
        tokio::select! {
            () = &mut stopped => break,
            () = flush_after(&mut flusher, interval) => {}
        }
    }
    flusher.flush().await;
}

async fn flush_after(flusher: &mut UsageRollupFlusher, interval: Duration) {
    tokio::time::sleep(interval).await;
    flusher.flush().await;
}

/// Resolves only on an explicit stop, never on a dropped handle.
async fn stop_requested(mut stop: watch::Receiver<bool>) {
    if stop.wait_for(|requested| *requested).await.is_err() {
        std::future::pending::<()>().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hung_console_cannot_outlast_the_final_flush_deadline() {
        let (stop, _stopped) = watch::channel(false);
        let hung = UsageRollupLoop {
            stop,
            task: tokio::spawn(std::future::pending()),
        };
        tokio::time::timeout(FINAL_FLUSH_TIMEOUT * 2, hung.shutdown())
            .await
            .expect("case=final-flush-bounded");
    }

    #[tokio::test]
    async fn dropped_handle_does_not_stop_the_loop() {
        let (stop, stopped) = watch::channel(false);
        drop(stop);
        let waited = tokio::time::timeout(Duration::from_millis(50), stop_requested(stopped)).await;
        assert!(waited.is_err(), "case=only-explicit-stop-ends-the-loop");
    }
}
