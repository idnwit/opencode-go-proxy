//! The pool-sync background loop of the remote composition.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rules 0-3: at a fixed
//! interval the proxy reports runtime key status upstream and reconciles its
//! runtime pool to the authoritative set the console service returns. A
//! failed round leaves the last-known pool in place — inference continues
//! because validate is the fail-closed gate. Key material replaces in full
//! each round because the response carries the complete authoritative set.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use ocp_edge_forward::{SharedAliases, SharedKeyMaterial};
use ocp_internal_api::{
    AliasWire, AuthoritativeKeyWire, OpsReportWire, PoolSyncRequest, PoolSyncResponse,
};
use ocp_internal_client::{ClientError, InternalClient};
use ocp_kernel_keypool::KeyId;
use ocp_pipeline_transforms::SharedUsageExtension;

use crate::ProductionForwarder;
use crate::provider_registry::ProviderAssemblyConfig;
use crate::shared_upstream::SharedUpstream;

/// The one console call the sync loop makes, extracted so failure handling is
/// testable without an HTTP server.
pub(crate) trait PoolSyncClient {
    /// Posts the runtime report and returns the authoritative sets.
    fn sync_pool(
        &self,
        request: &PoolSyncRequest,
    ) -> impl Future<Output = Result<PoolSyncResponse, ClientError>> + Send;
}

impl PoolSyncClient for InternalClient {
    async fn sync_pool(&self, request: &PoolSyncRequest) -> Result<PoolSyncResponse, ClientError> {
        self.pool_sync(request).await
    }
}

/// Spawns the pool-sync loop on the current runtime.
///
/// Shutdown contract: the task is detached and owns no teardown state. It
/// ends when the runtime shuts down; there is no join handle and callers must
/// not wait for a final round. Durable state is written by the request path,
/// so an interrupted round only loses one interval of reconciliation. The
/// first round runs immediately — before it succeeds the pool is empty and
/// validation fails closed, exactly spec rule 0.
#[allow(
    clippy::too_many_arguments,
    reason = "composition root passes each long-lived handle once"
)]
pub(crate) fn spawn_pool_sync_loop(
    forwarders: Vec<(String, Arc<ProductionForwarder>)>,
    client: InternalClient,
    material: SharedKeyMaterial,
    aliases: SharedAliases,
    interval_secs: u64,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
    first_success: tokio::sync::watch::Sender<bool>,
    assembly: ProviderAssemblyConfig,
) {
    tokio::spawn(async move {
        loop {
            if sync_round(
                &forwarders,
                &client,
                &material,
                &aliases,
                clock(),
                &assembly,
            )
            .await
            {
                first_success.send_replace(true);
            }
            tokio::time::sleep(std::time::Duration::from_secs(interval_secs)).await;
        }
    });
}

/// One sync round: report runtime state up, reconcile the authoritative set
/// down. Clock reads are unix milliseconds to match the forwarder clock.
async fn sync_round<C>(
    forwarders: &[(String, Arc<ProductionForwarder>)],
    client: &C,
    material: &SharedKeyMaterial,
    aliases: &SharedAliases,
    now_unix_ms: u64,
    assembly: &ProviderAssemblyConfig,
) -> bool
where
    C: PoolSyncClient,
{
    let now_secs = now_unix_ms / 1000;
    let reports: Vec<_> = forwarders
        .iter()
        .map(|(_, forwarder)| forwarder.pool_sync_report(now_secs))
        .collect();
    let report = merged_report(&reports);
    let response = match client.sync_pool(&report).await {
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
    apply_response(
        forwarders,
        material,
        aliases,
        response.keys(),
        response.aliases(),
        now_secs,
        assembly,
    );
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

/// Merges per-partition runtime reports into one sync request: every key
/// status plus the single cumulative ops payload the partitions share.
fn merged_report(reports: &[PoolSyncRequest]) -> PoolSyncRequest {
    let statuses = reports
        .iter()
        .flat_map(|report| report.keys().iter().cloned())
        .collect();
    let ops = reports.iter().find_map(|report| report.ops()).map(|first| {
        OpsReportWire::new(
            first.boot_id().to_owned(),
            first.bounds_ms().to_vec(),
            reports
                .iter()
                .filter_map(|report| report.ops())
                .flat_map(|ops| ops.keys().iter().cloned())
                .collect(),
        )
    });
    PoolSyncRequest::new(statuses).with_ops(ops)
}

fn apply_response(
    forwarders: &[(String, Arc<ProductionForwarder>)],
    material: &SharedKeyMaterial,
    aliases: &SharedAliases,
    keys: &[AuthoritativeKeyWire],
    authoritative_aliases: Option<&[AliasWire]>,
    now: u64,
    assembly: &ProviderAssemblyConfig,
) {
    let mut materials = HashMap::new();
    let mut valid = Vec::new();
    for (provider, forwarder) in forwarders {
        let mut clients = HashMap::new();
        let mut extensions = HashMap::new();
        let partition = assemble_partition(provider, keys, assembly);
        for (key, client, extension) in partition {
            clients.insert(key.material().expose().to_owned(), client);
            extensions.insert(KeyId::new(key.key_id()), extension);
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
    // The alias set is replaced wholesale only after a successful round and
    // only when the console carries the field: an older console omits it and
    // keeps the last-known set, while present-empty clears it authoritatively.
    if let Some(authoritative_aliases) = authoritative_aliases {
        let provider_ids: Vec<String> = forwarders
            .iter()
            .map(|(provider, _)| provider.clone())
            .collect();
        let installable = installable_aliases(authoritative_aliases, &provider_ids);
        aliases.replace_all(&installable);
    }
}

/// Drops alias ids that collide with registered provider ids.
///
/// The console rejects such ids, so a row carrying one is legacy state; the
/// router would refuse to resolve it anyway, and installing it would only
/// advertise a name that does not route as an alias.
fn installable_aliases(aliases: &[AliasWire], providers: &[String]) -> Vec<AliasWire> {
    aliases
        .iter()
        .filter(|alias| {
            let blocked = providers.iter().any(|provider| provider == alias.id());
            if blocked {
                tracing::warn!(
                    alias = alias.id(),
                    "alias id equals a registered provider id; not installed"
                );
            }
            !blocked
        })
        .cloned()
        .collect()
}

fn assemble_partition(
    provider: &str,
    keys: &[AuthoritativeKeyWire],
    assembly: &ProviderAssemblyConfig,
) -> Vec<(AuthoritativeKeyWire, SharedUpstream, SharedUsageExtension)> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use ocp_edge_forward::test_support::alias_ids;
    use ocp_internal_api::{AliasTargetWire, AliasWire};

    struct FakeClient(Result<PoolSyncResponse, ClientError>);

    impl PoolSyncClient for FakeClient {
        async fn sync_pool(
            &self,
            _request: &PoolSyncRequest,
        ) -> Result<PoolSyncResponse, ClientError> {
            self.0.clone()
        }
    }

    fn assembly() -> ProviderAssemblyConfig {
        ProviderAssemblyConfig {
            opencode_base_url: "http://127.0.0.1:1".to_owned(),
            deepseek_base_url: "http://127.0.0.1:1".to_owned(),
            local_openai_base_url: "http://127.0.0.1:1".to_owned(),
            user_agent: "test".to_owned(),
        }
    }

    fn alias(id: &str) -> AliasWire {
        AliasWire::new(id, vec![AliasTargetWire::new("p", "m", 1)])
    }

    #[tokio::test]
    async fn failed_sync_round_keeps_last_known_aliases() {
        let aliases = SharedAliases::new();
        aliases.replace_all(&[alias("fast")]);
        let client = FakeClient(Err(ClientError::Unreachable));
        let ok = sync_round(
            &[],
            &client,
            &SharedKeyMaterial::new(),
            &aliases,
            0,
            &assembly(),
        )
        .await;
        assert!(!ok, "case=round-failed");
        assert!(
            alias_ids(&aliases).iter().any(|id| id == "fast"),
            "case=last-known-kept"
        );
    }

    #[tokio::test]
    async fn absent_alias_field_keeps_last_known_table() {
        let aliases = SharedAliases::new();
        aliases.replace_all(&[alias("fast")]);
        // A console without alias support omits the field entirely.
        let client = FakeClient(Ok(PoolSyncResponse::new(vec![])));
        let ok = sync_round(
            &[],
            &client,
            &SharedKeyMaterial::new(),
            &aliases,
            0,
            &assembly(),
        )
        .await;
        assert!(ok, "case=round-succeeded");
        assert!(
            alias_ids(&aliases).iter().any(|id| id == "fast"),
            "case=absent keeps last-known"
        );
    }

    #[tokio::test]
    async fn successful_sync_round_replaces_alias_table_authoritatively() {
        let aliases = SharedAliases::new();
        aliases.replace_all(&[alias("fast")]);
        let client = FakeClient(Ok(
            PoolSyncResponse::new(vec![]).with_aliases(vec![alias("smart")])
        ));
        let ok = sync_round(
            &[],
            &client,
            &SharedKeyMaterial::new(),
            &aliases,
            0,
            &assembly(),
        )
        .await;
        assert!(ok, "case=round-succeeded");
        assert!(
            !alias_ids(&aliases).iter().any(|id| id == "fast"),
            "case=removed by authority"
        );
        assert!(
            alias_ids(&aliases).iter().any(|id| id == "smart"),
            "case=installed"
        );
    }

    #[test]
    fn provider_id_aliases_are_not_installed() {
        let kept = installable_aliases(&[alias("cloud"), alias("fast")], &["cloud".to_owned()]);
        assert_eq!(kept.len(), 1, "case=provider-id filtered");
        assert_eq!(kept[0].id(), "fast");
    }
}
