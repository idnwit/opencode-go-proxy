//! The pool-sync background loop of the remote composition.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rules 0-3: at a fixed
//! interval the proxy reports runtime key status upstream and reconciles its
//! runtime pool to the authoritative set the account service returns. A
//! failed round leaves the last-known pool in place — inference continues
//! because validate is the fail-closed gate. Key material replaces in full
//! each round because the response carries the complete authoritative set.

use std::collections::HashMap;
use std::sync::Arc;

use ocp_edge_forward::SharedKeyMaterial;
use ocp_internal_client::InternalClient;

use crate::ProductionForwarder;

/// Spawns the pool-sync loop on the current runtime.
///
/// The loop runs until the runtime stops; v1 has no explicit shutdown handle
/// because the task is pure poll-and-apply with no teardown state. The first
/// round runs immediately — before it succeeds the pool is empty and
/// validation fails closed, exactly spec rule 0.
pub(crate) fn spawn_pool_sync_loop(
    forwarder: Arc<ProductionForwarder>,
    client: InternalClient,
    material: SharedKeyMaterial,
    interval_secs: u64,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    first_success: tokio::sync::watch::Sender<bool>,
) {
    tokio::spawn(async move {
        loop {
            if sync_round(&forwarder, &client, &material, clock()).await {
                first_success.send_replace(true);
            }
            tokio::time::sleep(std::time::Duration::from_secs(interval_secs)).await;
        }
    });
}

/// One sync round: report runtime state up, reconcile the authoritative set
/// down. Clock reads are unix milliseconds to match the forwarder clock.
async fn sync_round(
    forwarder: &ProductionForwarder,
    client: &InternalClient,
    material: &SharedKeyMaterial,
    now_unix_ms: u64,
) -> bool {
    let now_secs = now_unix_ms / 1000;
    let report = forwarder.pool_sync_report(now_secs);
    let response = match client.pool_sync(&report).await {
        Ok(response) => response,
        Err(error) => {
            // Spec rule 1: a failed round leaves the last-known pool in
            // place; validation remains the fail-closed gate.
            tracing::warn!(
                code = error.code(),
                "pool sync round failed; keeping last-known pool"
            );
            return false;
        }
    };
    let keys = response.keys();
    let materials: HashMap<String, String> = keys
        .iter()
        .map(|key| (key.key_id().to_owned(), key.material().expose().to_owned()))
        .collect();
    // Material lands before pool reconciliation so a key never enters the
    // pool ahead of the secret it authenticates with.
    material.replace_all(materials);
    forwarder.apply_pool_sync(keys, now_secs);
    tracing::debug!(keys = keys.len(), "pool sync round applied");
    true
}
