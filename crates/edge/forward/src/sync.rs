//! Pool-sync reconciliation: converging the runtime pool to the
//! authoritative key set of `docs/specs/core/06-account-service.md`.
//!
//! The pure decision function [`reconcile_ops`] is the deterministic core:
//! given the current runtime statuses and one authoritative sync response it
//! computes the add, remove, and enablement operations that converge the
//! pool. The forwarder applies them under its single pool lock. Cooldown is
//! never touched — it is purely proxy runtime state the console service
//! never overrides (pool-sync rule 5).

use ocp_internal_api::{
    AuthoritativeKeyWire, DisableCauseWire, ErrorClassWire, ErrorCountWire, FailoverCountWire,
    FailoverReasonWire, FailureClassWire, KeyOpsWire, MeterSnapshotWire, MeterStatusWire,
    MetersWire, ModelCountWire, OpsHistogramWire, OpsReportWire, PoolSyncRequest,
    RuntimeKeyStatusWire, ServedCountWire, ServedStatusWire,
};
use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPool, KeyStatus, MeterSnapshot, MeterStatus,
};
use ocp_upstream_contract::{UpstreamClient, UpstreamCredential};

use crate::service::Forwarder;
use crate::service::parse_catalog_models;

/// One pool mutation reconciling runtime state toward the authoritative set.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ReconcileOp {
    /// The key enters the pool; it seeds active and enablement ops follow.
    Add(KeyId),
    /// The key leaves the pool entirely; sticky sessions rebind on their
    /// next request exactly as if the key had failed upstream.
    Remove(KeyId),
    /// Operator or latched-cause enablement applies to a pooled key.
    SetEnabled(KeyId, bool),
    /// Operator free-model eligibility applies to a pooled key.
    SetFreeModelsEnabled(KeyId, bool),
    /// Clears only the runtime invalid-credential latch of a pooled key.
    ClearInvalidCredential(KeyId),
}

/// Computes the operations converging the runtime pool to one authoritative
/// key set.
///
/// Rules from `docs/specs/core/06-account-service.md` pool-sync rule 5:
/// cause-disabled applies as disabled until told otherwise; enablement is
/// authoritative both ways, so a key the service reports enabled resumes —
/// including the explicit admin re-enable that clears an invalid-credential
/// latch. Keys already in the desired state yield no operation, which keeps
/// cooldown state untouched: enablement ops only ever fire on lifecycle
/// transitions, never on active or cooling keys.
pub fn reconcile_ops(
    current: &[KeyStatus],
    authoritative: &[AuthoritativeKeyWire],
) -> Vec<ReconcileOp> {
    let mut ops = Vec::new();
    for status in current {
        let known = authoritative
            .iter()
            .any(|key| key.key_id() == status.key_id().as_str());
        if !known {
            ops.push(ReconcileOp::Remove(status.key_id().clone()));
        }
    }
    for key in authoritative {
        match current.iter().find(|s| s.key_id().as_str() == key.key_id()) {
            None => ops.extend(ops_for_new_key(key)),
            Some(status) => ops.extend(ops_for_existing_key(key, status)),
        }
    }
    ops
}

/// The effective authoritative disablement of one key.
///
/// The invalid-credential latch: the proxy applies cause-disabled as
/// disabled until the service reports enablement again, which only an
/// explicit admin re-enable produces.
fn authoritatively_disabled(key: &AuthoritativeKeyWire) -> bool {
    let invalid_cause = key.disable_cause() == Some(DisableCauseWire::InvalidCredential);
    !key.enabled() || invalid_cause
}

/// Operations converging a key absent from the runtime pool: it enters, and
/// non-default enablement applies on top of the active seed state.
fn ops_for_new_key(key: &AuthoritativeKeyWire) -> Vec<ReconcileOp> {
    let id = KeyId::new(key.key_id());
    let mut ops = vec![ReconcileOp::Add(id.clone())];
    if authoritatively_disabled(key) {
        ops.push(ReconcileOp::SetEnabled(id.clone(), false));
    }
    if !key.free_models_enabled() {
        ops.push(ReconcileOp::SetFreeModelsEnabled(id, false));
    }
    ops
}

/// The enablement operation reconciling one pooled key toward its
/// authoritative state, or `None` when the lifecycle already matches.
fn enablement_op(
    key: &AuthoritativeKeyWire,
    status: &KeyStatus,
    id: &KeyId,
) -> Option<ReconcileOp> {
    let invalid_cause = key.disable_cause() == Some(DisableCauseWire::InvalidCredential);
    let disabled = authoritatively_disabled(key);
    let manual_cause = disabled && !invalid_cause;
    let currently_disabled = status.lifecycle() == KeyLifecycle::Disabled;
    let invalid_latched = status.disabled_reason() == Some(DisableReason::InvalidCredential);
    if key.enabled() && key.clear_invalid_credential() && invalid_latched {
        return Some(ReconcileOp::ClearInvalidCredential(id.clone()));
    }
    if disabled && (!currently_disabled || (manual_cause && invalid_latched)) {
        // A manual disable replaces a local invalid-credential latch so the
        // operator sees the authoritative cause.
        return Some(ReconcileOp::SetEnabled(id.clone(), false));
    }
    if !disabled && currently_disabled {
        return Some(ReconcileOp::SetEnabled(id.clone(), true));
    }
    None
}

/// Operations converging one pooled key: enablement transitions plus
/// free-model eligibility drift.
fn ops_for_existing_key(key: &AuthoritativeKeyWire, status: &KeyStatus) -> Vec<ReconcileOp> {
    let id = KeyId::new(key.key_id());
    let mut ops = Vec::new();
    if let Some(op) = enablement_op(key, status, &id) {
        ops.push(op);
    }
    if status.free_models_enabled() != key.free_models_enabled() {
        ops.push(ReconcileOp::SetFreeModelsEnabled(
            id,
            key.free_models_enabled(),
        ));
    }
    ops
}

/// Applies one reconciliation operation set to the pool.
///
/// Unknown-key errors are impossible by construction (operations derive from
/// live statuses of this same pool) and are logged rather than silently
/// dropped; a duplicate add is idempotent success for the running pool.
pub(crate) fn apply_ops(pool: &mut KeyPool, ops: &[ReconcileOp]) {
    for op in ops {
        let result = match op {
            ReconcileOp::Add(id) => pool.add_key(id.clone()),
            ReconcileOp::Remove(id) => pool.remove_key(id),
            ReconcileOp::SetEnabled(id, enabled) => pool.set_enabled(id, *enabled),
            ReconcileOp::SetFreeModelsEnabled(id, enabled) => {
                pool.set_free_models_enabled(id, *enabled)
            }
            ReconcileOp::ClearInvalidCredential(id) => pool.clear_invalid_credential(id),
        };
        if let Err(error) = result {
            tracing::warn!(code = error.code(), "pool reconciliation op rejected");
        }
    }
}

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
        if let Ok(catalog) = self.upstream.model_catalog(credential).await {
            *self.catalog_models.write() = parse_catalog_models(catalog.as_bytes());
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

/// Converts live runtime statuses into the sync-request wire report.
pub fn runtime_report(statuses: &[KeyStatus]) -> PoolSyncRequest {
    let keys = statuses
        .iter()
        .map(|status| {
            let last_failure = match status.disabled_reason() {
                Some(DisableReason::InvalidCredential) => Some(FailureClassWire::InvalidCredential),
                _ => None,
            };
            RuntimeKeyStatusWire::new(
                status.key_id().as_str().to_owned(),
                status.sticky_sessions() as u64,
                meters_wire(status),
            )
            .with_cooldown_until(status.cooldown_until_unix())
            .with_last_failure(last_failure)
            .with_invalid_credential_observed_at(status.invalid_credential_observed_at_unix())
        })
        .collect();
    PoolSyncRequest::new(keys)
}

/// Converts kernel meter snapshots to wire form; a snapshot the wire cannot
/// represent (percent above 100) degrades to absent, because one meter never
/// justifies dropping the whole sync round.
fn meters_wire(status: &KeyStatus) -> MetersWire {
    fn convert(snapshot: Option<&MeterSnapshot>) -> Option<MeterSnapshotWire> {
        let snapshot = snapshot?;
        let status = match snapshot.status() {
            MeterStatus::Ok => MeterStatusWire::Ok,
            MeterStatus::RateLimited => MeterStatusWire::RateLimited,
        };
        match MeterSnapshotWire::new(
            status,
            snapshot.percent(),
            snapshot.resets_at_unix(),
            snapshot.observed_at_unix(),
        ) {
            Ok(wire) => Some(wire),
            Err(error) => {
                tracing::warn!(
                    code = error.code(),
                    "meter snapshot dropped from sync report"
                );
                None
            }
        }
    }
    let meters = status.meters();
    MetersWire::new(
        convert(meters.rolling()),
        convert(meters.weekly()),
        convert(meters.monthly()),
    )
    .with_availability(meters.availability().map(|snapshot| {
        ocp_internal_api::AvailabilityWire {
            available: snapshot.available,
            observed_at_unix: snapshot.observed_at_unix,
            balances: snapshot.balances.clone(),
        }
    }))
}

/// Converts the forwarder ops snapshot into the sync-report wire payload of
/// docs/specs/core/06-account-service.md sync rule 3.
pub fn ops_report_wire(snapshot: &crate::ops::OpsSnapshot) -> OpsReportWire {
    fn error_class(class: crate::ops::ErrorClass) -> ErrorClassWire {
        match class {
            crate::ops::ErrorClass::RateLimited => ErrorClassWire::RateLimited,
            crate::ops::ErrorClass::Upstream5xx => ErrorClassWire::Upstream5xx,
            crate::ops::ErrorClass::Upstream4xx => ErrorClassWire::Upstream4xx,
            crate::ops::ErrorClass::Network => ErrorClassWire::Network,
            crate::ops::ErrorClass::InvalidCredential => ErrorClassWire::InvalidCredential,
            crate::ops::ErrorClass::ClientAbort => ErrorClassWire::ClientAbort,
        }
    }
    fn failover_reason(reason: crate::ops::FailoverReason) -> FailoverReasonWire {
        match reason {
            crate::ops::FailoverReason::RateLimited => FailoverReasonWire::RateLimited,
            crate::ops::FailoverReason::Upstream5xx => FailoverReasonWire::Upstream5xx,
            crate::ops::FailoverReason::Network => FailoverReasonWire::Network,
            crate::ops::FailoverReason::InvalidCredential => FailoverReasonWire::InvalidCredential,
        }
    }
    fn served_status(status: &str) -> ServedStatusWire {
        match status {
            "incomplete" => ServedStatusWire::Incomplete,
            "failed" => ServedStatusWire::Failed,
            _ => ServedStatusWire::Completed,
        }
    }
    fn histograms(
        entries: &[(String, [u64; crate::ops::HISTOGRAM_SLOTS])],
    ) -> Vec<OpsHistogramWire> {
        entries
            .iter()
            .map(|(model, counts)| OpsHistogramWire::new(model.clone(), counts.to_vec()))
            .collect()
    }
    let keys = snapshot
        .keys
        .iter()
        .map(|(key, ops)| {
            KeyOpsWire::new(
                key.clone(),
                ops.served
                    .iter()
                    .map(|(model, status, count)| {
                        ServedCountWire::new(model.clone(), served_status(status), *count)
                    })
                    .collect(),
                ops.errors
                    .iter()
                    .map(|(class, count)| ErrorCountWire::new(error_class(*class), *count))
                    .collect(),
                ops.errors_5xx_by_model
                    .iter()
                    .map(|(model, count)| ModelCountWire::new(model.clone(), *count))
                    .collect(),
                ops.failovers
                    .iter()
                    .map(|(reason, count)| FailoverCountWire::new(failover_reason(*reason), *count))
                    .collect(),
                histograms(&ops.ttft_ms),
                histograms(&ops.generation_ms),
            )
        })
        .collect();
    OpsReportWire::new(snapshot.boot_id.clone(), snapshot.bounds_ms.to_vec(), keys)
}

/// Conversion from the provider-neutral contract view to the wire shape;
/// lives here because internal-api deliberately knows nothing of the
/// upstream contract.
fn rate_wire(rate: &ocp_upstream_contract::PriceRate) -> ocp_internal_api::PriceRateWire {
    ocp_internal_api::PriceRateWire {
        peak: rate.peak().to_owned(),
        offpeak: rate.offpeak().map(str::to_owned),
    }
}

/// Converts one contract catalog entry to wire form.
pub fn priced_model_wire(
    model: &ocp_upstream_contract::PricedModel,
) -> ocp_internal_api::PricedModelWire {
    let pricing = model.pricing();
    ocp_internal_api::PricedModelWire {
        id: model.id().to_owned(),
        name: model.name().map(str::to_owned),
        input: pricing.and_then(|p| p.input.as_ref()).map(rate_wire),
        cache_read: pricing.and_then(|p| p.cache_read.as_ref()).map(rate_wire),
        output: pricing.and_then(|p| p.output.as_ref()).map(rate_wire),
    }
}
