//! `POST /proxy/pool/sync`: runtime reports in, authoritative key set out.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rules: the proxy reports
//! per-key runtime state and meter snapshots; the console service records
//! them as last-known, applies the invalid-credential latch, and answers the
//! full authoritative key set including key material and operator enablement.
//!
//! Disable-cause ownership per the spec:
//! - operator disable is console-service authoritative: storage enablement
//!   with cause `manual`, and operator enable clears the cause.
//! - invalid-credential disable is latched only when the proxy's failure
//!   observation is newer than the key's last enablement. The cause persists
//!   in storage across restarts; the registry hydrates its latch from stored
//!   invalid-credential disables. After an admin re-enable, sync repeats
//!   `clear_invalid_credential` until the proxy no longer reports the stale
//!   failure, breaking the stale-report re-latch loop without weakening the
//!   latch for genuinely new 401/403 evidence.
//! - cooldown is purely proxy runtime state: recorded for rendering, never
//!   part of the authoritative response.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use parking_lot::RwLock;

use ocp_internal_api::{
    AliasTargetWire, AliasWire, AuthoritativeKeyWire, DisableCauseWire, FailureClassWire,
    KeyMaterial, PoolSyncRequest, PoolSyncResponse, RuntimeKeyStatusWire,
};
use ocp_kernel_keypool::{DisableReason, KeyId};
use ocp_storage_contract::{
    AliasStore, KeyPoolStore, OpsCheckpointStore, StorageError, StoredUpstreamKey,
};

use crate::error::AccountError;

#[derive(Clone)]
struct AuthoritativeEntry {
    provider: String,
    enabled: bool,
    free_models_enabled: bool,
    disable_cause: Option<DisableReason>,
}

/// Last-known runtime pool state reported by the proxy, for console rendering.
///
/// Interior mutability uses scope-local `RwLock`s per
/// `.rules/architecture.md` §Ownership: guards acquire and release inside
/// single synchronous functions, never across an await point or I/O.
/// Cloning shares one registry so the sync writer
/// and pool inspector observe the same owner state.
#[derive(Clone)]
pub struct RuntimeRegistry {
    statuses: Arc<RwLock<HashMap<String, RuntimeKeyStatusWire>>>,
    meter_refresh: Arc<RwLock<std::collections::HashSet<String>>>,
    latches: Arc<RwLock<HashSet<String>>>,
    authoritative: Arc<RwLock<BTreeMap<String, AuthoritativeEntry>>>,
}

impl RuntimeRegistry {
    /// Creates an empty runtime registry.
    pub fn new() -> Self {
        Self {
            statuses: Arc::new(RwLock::new(HashMap::new())),
            meter_refresh: Arc::new(RwLock::new(std::collections::HashSet::new())),
            latches: Arc::new(RwLock::new(HashSet::new())),
            authoritative: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    /// Returns the last-known runtime status of one key, when reported.
    pub fn status(&self, key_id: &str) -> Option<RuntimeKeyStatusWire> {
        self.statuses.read().get(key_id).cloned()
    }

    /// Records an operator meter-refresh request for one key
    /// (`docs/specs/core/06-account-service.md` refresh-on-demand).
    pub fn request_meter_refresh(&self, key_id: &str) {
        self.meter_refresh.write().insert(key_id.to_owned());
    }

    /// Drains pending meter-refresh requests: they ride exactly one sync
    /// response and are then gone, intentionally at-most-once.
    pub fn take_meter_refresh(&self) -> Vec<String> {
        std::mem::take(&mut *self.meter_refresh.write())
            .into_iter()
            .collect()
    }

    /// Returns authoritative key ids, enablement, free-model eligibility, and persisted disable cause.
    pub(crate) fn authoritative_entries(&self) -> Vec<(String, bool, bool, Option<DisableReason>)> {
        self.authoritative
            .read()
            .iter()
            .map(|(id, entry)| {
                (
                    id.clone(),
                    entry.enabled,
                    entry.free_models_enabled,
                    entry.disable_cause,
                )
            })
            .collect()
    }

    /// Returns whether the invalid-credential latch is tracked for one key.
    pub(crate) fn is_latched(&self, key_id: &str) -> bool {
        self.latches.read().contains(key_id)
    }

    fn record_report(&self, report: &RuntimeKeyStatusWire) {
        self.statuses
            .write()
            .insert(report.key_id().to_owned(), report.clone());
    }

    fn clear_latch(&self, key_id: &str) {
        self.latches.write().remove(key_id);
    }

    /// Hydrates latches from stored causes: disabled invalid-credential keys
    /// re-arm the latch after restart; any other stored disable retires it.
    /// Enabled keys keep a tracked latch so recovery can signal the proxy.
    fn sync_causes(&self, stored: &[StoredUpstreamKey]) {
        let mut latches = self.latches.write();
        for key in stored {
            if key.enabled() {
                continue;
            }
            let id = key.id().as_str().to_owned();
            if key.disable_cause() == Some(DisableReason::InvalidCredential) {
                latches.insert(id);
            } else {
                latches.remove(&id);
            }
        }
    }

    fn record_authoritative(&self, stored: &[StoredUpstreamKey]) {
        let mut authoritative = self.authoritative.write();
        authoritative.clear();
        for key in stored {
            authoritative.insert(
                key.id().as_str().to_owned(),
                AuthoritativeEntry {
                    provider: key.provider().to_owned(),
                    enabled: key.enabled(),
                    free_models_enabled: key.free_models_enabled(),
                    disable_cause: key.disable_cause(),
                },
            );
        }
    }

    /// Returns the key ids one provider serves, in deterministic order.
    pub(crate) fn key_ids_for_provider(&self, provider: &str) -> Vec<String> {
        self.authoritative
            .read()
            .iter()
            .filter(|(_, entry)| entry.provider == provider)
            .map(|(id, _)| id.clone())
            .collect()
    }
}

impl Default for RuntimeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

fn disable_cause_wire(reason: Option<DisableReason>) -> Option<DisableCauseWire> {
    Some(match reason.unwrap_or(DisableReason::Manual) {
        DisableReason::Manual => DisableCauseWire::Manual,
        DisableReason::InvalidCredential => DisableCauseWire::InvalidCredential,
    })
}

/// Applies one sync round: records reports, latches invalid credentials, and
/// answers the authoritative key set.
///
/// The epoch rule is the recovery invariant of spec rule 5: a failure report
/// latches only when its proxy-side observation instant is strictly newer
/// than storage's last enablement instant. Storage enforces the comparison
/// atomically with the disable write, so a race with admin re-enable cannot
/// re-disable the key, while a genuinely new observation after re-enable
/// still latches.
pub async fn sync<S>(
    storage: &S,
    registry: &RuntimeRegistry,
    request: &PoolSyncRequest,
    now_unix_s: u64,
) -> Result<PoolSyncResponse, AccountError>
where
    S: KeyPoolStore + OpsCheckpointStore + AliasStore,
{
    apply_reports(storage, registry, request).await?;
    let mut stored = storage.list_upstream_keys().await?;
    // `P1`: telemetry never blocks key disables or alias changes. Counters
    // are cumulative and the checkpoint advances only atomically with a
    // successful ingestion, so the next round carries this round's delta.
    if let Err(error) = crate::ops_ingest::ingest_ops(storage, now_unix_s, &stored, request).await {
        tracing::warn!(
            code = error.code(),
            "ops ingestion failed; next sync round catches up"
        );
    }
    stored.sort_by(|a, b| a.id().cmp(b.id()));
    registry.sync_causes(&stored);
    registry.record_authoritative(&stored);
    let keys = stored
        .iter()
        .map(|key| authoritative_wire(registry, request, key))
        .collect();
    let refresh = registry.take_meter_refresh();
    let aliases = authoritative_aliases(storage).await?;
    Ok(PoolSyncResponse::new(keys)
        .with_meter_refresh(refresh)
        .with_aliases(aliases))
}

/// Reads the authoritative alias set for the sync response.
///
/// Drafts (no targets) are console editing state, never servable, so they do
/// not cross the channel: `docs/specs/core/10-model-aliases.md` requires 1..N
/// targets. Disabled aliases stay out for the same reason — only enabled
/// definitions install into the proxy table. Corrupt stored definitions also
/// stay out rather than poisoning the proxy's routing table.
async fn authoritative_aliases<S>(storage: &S) -> Result<Vec<AliasWire>, AccountError>
where
    S: AliasStore,
{
    let stored = storage.list_aliases().await?;
    Ok(stored
        .iter()
        .filter(|alias| alias.enabled())
        .filter_map(|alias| match alias.definition() {
            Ok(definition) => Some(AliasWire::new(
                definition.id(),
                definition
                    .targets()
                    .iter()
                    .map(|target| {
                        AliasTargetWire::new(target.provider(), target.model(), target.weight())
                            .with_native_stop(target.native_stop())
                    })
                    .collect(),
            )),
            Err(_) => {
                tracing::warn!(
                    alias = alias.id(),
                    "alias without a servable definition not synced"
                );
                None
            }
        })
        .collect())
}

/// Records reports and applies conditional invalid-credential latches.
async fn apply_reports<S>(
    storage: &S,
    registry: &RuntimeRegistry,
    request: &PoolSyncRequest,
) -> Result<(), AccountError>
where
    S: KeyPoolStore,
{
    for report in request.keys() {
        registry.record_report(report);
        if report.last_failure() != Some(FailureClassWire::InvalidCredential) {
            continue;
        }
        let Some(observed_at) = report.invalid_credential_observed_at_unix() else {
            tracing::warn!(
                key_id = report.key_id(),
                "invalid-credential report missing observation instant; not latched"
            );
            continue;
        };
        let id = KeyId::new(report.key_id());
        match storage.latch_invalid_credential(&id, observed_at).await {
            Ok(()) => {}
            Err(StorageError::NotFound) => {}
            Err(other) => return Err(AccountError::from(other)),
        }
    }
    Ok(())
}

/// Builds one authoritative key entry with its recovery signal.
fn authoritative_wire(
    registry: &RuntimeRegistry,
    request: &PoolSyncRequest,
    key: &StoredUpstreamKey,
) -> AuthoritativeKeyWire {
    let key_id = key.id().as_str().to_owned();
    let enabled = key.enabled();
    let current_report = request
        .keys()
        .iter()
        .find(|report| report.key_id() == key_id);
    let proxy_reports_invalid = current_report
        .is_some_and(|report| report.last_failure() == Some(FailureClassWire::InvalidCredential));
    let clear_invalid_credential = clear_signal(
        registry,
        &key_id,
        enabled,
        current_report.is_some(),
        proxy_reports_invalid,
    );
    let cause = if enabled {
        None
    } else {
        disable_cause_wire(key.disable_cause())
    };
    AuthoritativeKeyWire::new(
        key_id,
        KeyMaterial::new(key.secret().expose().to_owned()),
        enabled,
        cause,
    )
    .with_provider(key.provider().to_owned())
    .with_config_json(key.config_json().map(str::to_owned))
    .with_free_models_enabled(key.free_models_enabled())
    .with_clear_invalid_credential(clear_invalid_credential)
    .with_trace_enabled(key.trace_enabled())
}

/// Computes whether the response repeats the proxy's local latch clear.
fn clear_signal(
    registry: &RuntimeRegistry,
    key_id: &str,
    enabled: bool,
    reported: bool,
    proxy_reports_invalid: bool,
) -> bool {
    if !enabled {
        return false;
    }
    if !registry.is_latched(key_id) {
        // An enabled stored key reported invalid credential is necessarily
        // stale; keep signalling the clear across an account restart between
        // admin re-enable and recovery.
        return proxy_reports_invalid;
    }
    if reported && !proxy_reports_invalid {
        // Recovery completed: the proxy no longer carries the runtime latch,
        // so the account-side recovery signal can retire. Absent reports keep
        // the signal pending; repeating it is idempotent.
        registry.clear_latch(key_id);
        return false;
    }
    true
}

#[cfg(test)]
mod ops_isolation_tests;
#[cfg(test)]
mod tests;
