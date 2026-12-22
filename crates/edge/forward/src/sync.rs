//! Pool-sync reconciliation: converging the runtime pool to the
//! authoritative key set of `docs/specs/core/06-account-service.md`.
//!
//! The pure decision function [`reconcile_ops`] is the deterministic core:
//! given the current runtime statuses and one authoritative sync response it
//! computes the add, remove, and enablement operations that converge the
//! pool. The forwarder applies them under its single pool lock. Cooldown is
//! never touched — it is purely proxy runtime state the console service
//! never overrides (pool-sync rule 5).

mod reconcile;
mod wire;

use ocp_internal_api::{AuthoritativeKeyWire, PoolSyncRequest};
use ocp_kernel_keypool::{KeyId, KeyLifecycle};
use ocp_upstream_contract::{UpstreamClient, UpstreamCredential};

use crate::service::{Forwarder, parse_catalog_models};
use reconcile::apply_ops;

pub use reconcile::{ReconcileOp, reconcile_ops};
pub use wire::{ops_report_wire, priced_model_wire, runtime_report};

impl<U, V, K> Forwarder<U, V, K>
where
    U: UpstreamClient,
    V: crate::validate::ValidatePort,
    K: crate::material::KeyMaterialPort,
{
    /// Builds the upstream half of one sync round: runtime status of every
    /// pool key in wire form.
    ///
    /// `last_failure` reports the invalid-credential latch only — the kernel
    /// state machine does not retain the failure class of an active cooldown
    /// beyond the cooldown itself, so those classes stay absent rather than
    /// fabricated (`TBD:` richer per-key failure memory in the kernel).
    pub fn pool_sync_report(&self, now: u64) -> PoolSyncRequest {
        // docs/specs/core/06-account-service.md sync rule 3: the cumulative
        // ops counters ride every sync round; the console computes deltas
        // between successive reports keyed by the process boot id.
        let report = runtime_report(&self.pool_statuses(now))
            .with_ops(Some(ops_report_wire(&self.ops.snapshot())));
        self.attach_priced_models(report)
    }

    /// Rebuilds the sync request with priced-model entries attached per key.
    /// Keys are matched by id across the report; entries are display data,
    /// so a missing key simply keeps an empty list.
    fn attach_priced_models(&self, request: PoolSyncRequest) -> PoolSyncRequest {
        let models = self.priced_models.read().clone();
        if models.is_empty() {
            return request;
        }
        let keys = request
            .keys()
            .iter()
            .map(|status| {
                let entries = models
                    .get(status.key_id())
                    .map(|entries| entries.iter().map(priced_model_wire).collect())
                    .unwrap_or_default();
                status.clone().with_models(entries)
            })
            .collect();
        PoolSyncRequest::new(keys).with_ops(request.ops().cloned())
    }

    /// Applies one authoritative key set to the runtime pool.
    ///
    /// Removal, addition, and enablement reconcile exactly per
    /// [`reconcile_ops`]; cooldown state of surviving keys is never touched.
    /// Key material is the caller's concern: the composition root replaces
    /// the shared material map in the same round.
    pub fn apply_pool_sync(&self, authoritative: &[AuthoritativeKeyWire], now: u64) {
        self.with_pool(|pool| {
            let ops = reconcile_ops(&pool.statuses(now), authoritative);
            apply_ops(pool, &ops);
        });
        let traced = authoritative
            .iter()
            .filter(|key| key.trace_enabled())
            .map(|key| KeyId::new(key.key_id()))
            .collect();
        self.update_traced_upstream_keys(traced);
    }

    /// Polls upstream `/v1/usage` for every pool key and pushes the meter
    /// snapshots into the selection state machine, and refreshes the cached
    /// `free_models` set from the provider catalog.
    ///
    /// `docs/specs/core/06-account-service.md` pool-sync rule 6 moves meter
    /// polling ownership to the proxy in the two-service composition: the
    /// console service never holds the live pool, so only the proxy can
    /// observe upstream meters. Polling is sequential in v1 — the upstream
    /// adapter enforces its own per-call timeout, so a hung provider cannot
    /// stall the loop — and failed polls simply skip the key, leaving the
    /// last successful snapshot in place. Returns the number of keys whose
    /// meters were updated.
    pub async fn poll_upstream_meters(&self) -> usize {
        let now = (self.clock)() / 1000;
        let ids: Vec<KeyId> = self
            .pool_statuses(now)
            .iter()
            // Disabled keys are not polled: polling serves selection, and a
            // disabled key is never selected — continuing would be pure
            // noise against upstreams the operator already withdrew.
            .filter(|status| status.lifecycle() != KeyLifecycle::Disabled)
            .map(|status| status.key_id().clone())
            .collect();
        let secrets = match self.key_material().secrets().await {
            Ok(secrets) => secrets,
            Err(error) => {
                tracing::warn!(
                    code = ?error.code(),
                    "meter poll skipped: key material unreadable"
                );
                return 0;
            }
        };
        let mut updated = 0;
        let mut free_models_refreshed = false;
        for id in ids {
            let Some(secret) = secrets.get(id.as_str()) else {
                continue;
            };
            let credential = UpstreamCredential::new(secret.clone());
            if self.poll_one_meter(&id, &credential, now).await {
                updated += 1;
            }
            self.refresh_priced_models(&id, &credential).await;
            free_models_refreshed = self
                .maybe_refresh_free_models(&credential, free_models_refreshed)
                .await;
        }
        updated
    }

    /// Polls the given keys' meters immediately, outside the fixed interval
    /// (`docs/specs/core/06-account-service.md` refresh-on-demand). Keys not
    /// in this partition's pool or without key material are skipped — the
    /// caller broadcasts the same list to every partition forwarder.
    pub async fn refresh_meters_now(&self, key_ids: &[String]) {
        if key_ids.is_empty() {
            return;
        }
        let now = (self.clock)() / 1000;
        let secrets = match self.key_material().secrets().await {
            Ok(secrets) => secrets,
            Err(_) => return,
        };
        let pooled: std::collections::HashSet<String> = self
            .pool_statuses(now)
            .iter()
            .map(|status| status.key_id().as_str().to_owned())
            .collect();
        for key_id in key_ids {
            if !pooled.contains(key_id) {
                continue;
            }
            let Some(secret) = secrets.get(key_id.as_str()) else {
                continue;
            };
            let id = KeyId::new(key_id.clone());
            let credential = UpstreamCredential::new(secret.clone());
            self.poll_one_meter(&id, &credential, now).await;
            self.refresh_priced_models(&id, &credential).await;
        }
    }

    /// Refreshes one key's priced-model entries from the provider catalog;
    /// a failed fetch keeps the last snapshot, exactly like meter polling.
    async fn refresh_priced_models(&self, id: &KeyId, credential: &UpstreamCredential) {
        if let Ok(catalog) = self.upstream.model_catalog(credential).await {
            let parsed = self.upstream.priced_models(credential, catalog.as_bytes());
            self.priced_models
                .write()
                .insert(id.as_str().to_owned(), parsed);
        }
    }

    /// Refreshes the free-models set at most once per round, for the first
    /// enabled key whose fetch succeeds.
    async fn maybe_refresh_free_models(
        &self,
        credential: &UpstreamCredential,
        already_refreshed: bool,
    ) -> bool {
        if already_refreshed {
            return true;
        }
        self.refresh_free_models(credential).await
    }

    /// Polls `/v1/usage` for one key and pushes the meter snapshot into the
    /// selection state machine; a failed poll keeps the last snapshot.
    async fn poll_one_meter(&self, id: &KeyId, credential: &UpstreamCredential, now: u64) -> bool {
        match self.upstream.usage(credential).await {
            Ok(usage) => {
                self.update_pool_meters(id, crate::meters::to_kernel_meters(&usage, now));
                true
            }
            Err(error) => {
                tracing::info!(
                    key = %id.as_str(),
                    code = error.code(),
                    "meter poll failed for one key; keeping last snapshot"
                );
                false
            }
        }
    }

    /// Refreshes the cached `free_models` set from the provider catalog with
    /// one key's credential; a failed poll keeps the last snapshot.
    async fn refresh_free_models(&self, credential: &UpstreamCredential) -> bool {
        // A payload that does not parse is no evidence about the catalog, so
        // it keeps the last snapshot just like a failed fetch.
        if let Ok(catalog) = self.upstream.model_catalog(credential).await
            && let Some(models) = parse_catalog_models(catalog.as_bytes())
        {
            *self.catalog_models.write() = Some(models);
        }
        match self.upstream.free_models(credential).await {
            Ok(models) => {
                tracing::info!(count = models.len(), "free_models refreshed");
                self.update_free_models(models);
                true
            }
            Err(error) => {
                tracing::info!(
                    code = error.code(),
                    "free_models poll failed; keeping last snapshot"
                );
                false
            }
        }
    }
}
