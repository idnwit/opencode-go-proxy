//! The upstream meter-polling background loop of the proxy composition.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rule 6: in the split
//! composition the proxy owns upstream `/v1/usage` polling — it is the only
//! service holding key material. Polled snapshots feed key selection
//! directly (`02-key-pool.md` quota-awareness), and the pool-sync loop
//! re-exports them to the account service inside runtime status reports, so
//! one polling round serves both consumers.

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
/// The loop runs until the runtime stops; like the pool-sync loop v1 has no
/// explicit shutdown handle because the task is pure poll-and-apply. The
/// first round runs immediately so a boot-time rate-limited key is skipped
/// by selection within one provider round-trip rather than one interval.
pub(crate) fn spawn_meter_poll_loop(forwarder: Arc<ProductionForwarder>, interval_secs: u64) {
    tokio::spawn(async move {
        loop {
            let updated = forwarder.poll_upstream_meters().await;
            if updated > 0 {
                tracing::debug!(updated, "upstream meter poll round applied");
            }
            tokio::time::sleep(std::time::Duration::from_secs(interval_secs)).await;
        }
    });
}
