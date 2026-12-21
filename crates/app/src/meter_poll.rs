//! The upstream meter-polling background loop of the proxy composition.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rule 6: the proxy owns
//! upstream `/v1/usage` polling — it is the only service holding key
//! material. Polled snapshots feed key selection directly (`02-key-pool.md`
//! quota-awareness), and the pool-sync loop re-exports them to the console
//! service inside runtime status reports, so one polling round serves both
//! consumers.

use std::sync::Arc;

use crate::ProductionForwarder;

/// Default meter-polling interval in seconds.
///
/// Provider meters move on the order of minutes; one minute bounds the
/// staleness of rate-limit awareness without hammering the provider meter
/// endpoint — the same order of magnitude the console-side TTL cache used
/// in the single-binary composition.
pub const DEFAULT_METER_POLL_INTERVAL_SECS: u64 = 60;

/// Spawns the meter-polling loop on the current runtime.
///
/// Shutdown contract: the task is detached and owns no teardown state. It
/// ends when the runtime shuts down (or, before the first sync, when every
/// sender drops); there is no join handle and callers must not wait for a
/// final round. An interrupted round only loses the next refresh.
///
/// Per pool-sync rule 6 the first upstream meter round starts only after the
/// first successful pool sync — before then the proxy holds no key material,
/// so polling could only produce pointless unauthenticated traffic.
pub(crate) fn spawn_meter_poll_loop(
    forwarder: Arc<ProductionForwarder>,
    interval_secs: u64,
    mut first_sync: tokio::sync::watch::Receiver<bool>,
) {
    tokio::spawn(async move {
        if !wait_for_first_sync(&mut first_sync).await {
            return;
        }
        loop {
            let updated = forwarder.poll_upstream_meters().await;
            if updated > 0 {
                tracing::debug!(updated, "upstream meter poll round applied");
            }
            tokio::time::sleep(std::time::Duration::from_secs(interval_secs)).await;
        }
    });
}

/// Waits until pool sync reports its first success.
///
/// Factored out so the gate itself is testable without constructing the full
/// production forwarder type. Returns false when every sync sender is gone.
async fn wait_for_first_sync(first_sync: &mut tokio::sync::watch::Receiver<bool>) -> bool {
    loop {
        if *first_sync.borrow() {
            return true;
        }
        if first_sync.changed().await.is_err() {
            return *first_sync.borrow();
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn meter_gate_waits_for_first_successful_sync() {
        let (tx, mut rx) = tokio::sync::watch::channel(false);
        let waiting = tokio::spawn(async move { super::wait_for_first_sync(&mut rx).await });
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "case=still-waiting-before-sync");
        tx.send_replace(true);
        assert!(waiting.await.expect("gate task"), "case=opens-on-success");
    }

    #[tokio::test]
    async fn meter_gate_never_opens_when_sync_loop_is_gone() {
        let (tx, mut rx) = tokio::sync::watch::channel(false);
        drop(tx);
        assert!(
            !super::wait_for_first_sync(&mut rx).await,
            "case=dropped-sync-never-opens"
        );
    }
}
