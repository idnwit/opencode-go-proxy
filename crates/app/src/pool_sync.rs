//! The pool-sync background loop of the remote composition.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rules 0-3: at a fixed
//! interval the proxy reports runtime key status upstream and reconciles its
//! runtime pool to the authoritative set the console service returns. A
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
    forwarders: Vec<(String, Arc<ProductionForwarder>)>,
    client: InternalClient,
    material: SharedKeyMaterial,
    interval_secs: u64,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    first_success: tokio::sync::watch::Sender<bool>,
    assembly: crate::provider_registry::ProviderAssemblyConfig,
) {
    tokio::spawn(async move {
        loop {
            if sync_round(&forwarders, &client, &material, clock(), &assembly).await {
                first_success.send_replace(true);
            }
            tokio::time::sleep(std::time::Duration::from_secs(interval_secs)).await;
        }
    });
}

/// One sync round: report runtime state up, reconcile the authoritative set
/// down. Clock reads are unix milliseconds to match the forwarder clock.
async fn sync_round(
    forwarders: &[(String, Arc<ProductionForwarder>)],
    client: &InternalClient,
    material: &SharedKeyMaterial,
    now_unix_ms: u64,
    assembly: &crate::provider_registry::ProviderAssemblyConfig,
) -> bool {
    let now_secs = now_unix_ms / 1000;
    let reports: Vec<_> = forwarders
        .iter()
        .map(|(_, forwarder)| forwarder.pool_sync_report(now_secs))
        .collect();
    let statuses = reports
        .iter()
        .flat_map(|report| report.keys().iter().cloned())
        .collect();
    let ops = reports.iter().find_map(|report| report.ops()).map(|first| {
        ocp_internal_api::OpsReportWire::new(
            first.boot_id().to_owned(),
            first.bounds_ms().to_vec(),
            reports
                .iter()
                .filter_map(|report| report.ops())
                .flat_map(|ops| ops.keys().iter().cloned())
                .collect(),
        )
    });
    let report = ocp_internal_api::PoolSyncRequest::new(statuses).with_ops(ops);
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
    let refresh = response.meter_refresh().to_vec();
    apply_response(forwarders, material, response.keys(), now_secs, assembly);
    // Refresh-on-demand (spec sync rule 7): the operator-requested keys are
    // polled immediately after the round applies, outside the interval.
    // Every partition forwarder receives the same list; keys outside a
    // partition are skipped there.
    if !refresh.is_empty() {
        for (_, forwarder) in forwarders {
            forwarder.refresh_meters_now(&refresh).await;
        }
    }
    true
}

fn apply_response(
    forwarders: &[(String, Arc<ProductionForwarder>)],
    material: &SharedKeyMaterial,
    keys: &[ocp_internal_api::AuthoritativeKeyWire],
    now: u64,
    assembly: &crate::provider_registry::ProviderAssemblyConfig,
) {
    let mut materials = HashMap::new();
    let mut valid = Vec::new();
    for (provider, forwarder) in forwarders {
        let mut clients = HashMap::new();
        let mut extensions = HashMap::new();
        let partition = assemble_partition(provider, keys, assembly);
        for (key, client, extension) in partition {
            clients.insert(key.material().expose().to_owned(), client);
            extensions.insert(ocp_kernel_keypool::KeyId::new(key.key_id()), extension);
            materials.insert(key.key_id().to_owned(), key.material().expose().to_owned());
            valid.push(key);
        }
        forwarder.upstream().replace_clients(clients);
        forwarder.update_key_extensions(extensions);
    }
    material.replace_all(materials);
    for (provider, forwarder) in forwarders {
        let partition: Vec<_> = valid
            .iter()
            .filter(|key| key.provider() == provider)
            .cloned()
            .collect();
        forwarder.apply_pool_sync(&partition, now);
    }
}

fn assemble_partition(
    provider: &str,
    keys: &[ocp_internal_api::AuthoritativeKeyWire],
    assembly: &crate::provider_registry::ProviderAssemblyConfig,
) -> Vec<(
    ocp_internal_api::AuthoritativeKeyWire,
    crate::shared_upstream::SharedUpstream,
    ocp_pipeline_transforms::SharedUsageExtension,
)> {
    keys.iter()
        .filter(|key| key.provider() == provider)
        .filter_map(|key| {
            match assembly.assemble(
                provider,
                key.material().expose(),
                key.config_json().unwrap_or("{}"),
            ) {
                Ok((client, extension)) => Some((key.clone(), client, extension)),
                Err(_) => {
                    tracing::warn!(
                        key_id = key.key_id(),
                        "invalid provider configuration excluded from pool"
                    );
                    None
                }
            }
        })
        .collect()
}
