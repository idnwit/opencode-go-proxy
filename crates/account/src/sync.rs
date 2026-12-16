//! `POST /internal/pool/sync`: runtime reports in, authoritative key set out.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rules: the proxy reports
//! per-key runtime state and meter snapshots; the account service records
//! them as last-known, applies the invalid-credential latch, and answers the
//! full authoritative key set including key material and operator enablement.
//!
//! Disable-cause ownership per the spec:
//! - operator disable is account-service authoritative: storage enablement.
//! - invalid-credential disable is latched only when the proxy's failure
//!   observation is newer than the key's last enablement. After an admin
//!   re-enable, sync repeats `clear_invalid_credential` until the proxy no
//!   longer reports the stale failure, breaking the stale-report re-latch
//!   loop without weakening the latch for genuinely new 401/403 evidence.
//! - cooldown is purely proxy runtime state: recorded for rendering, never
//!   part of the authoritative response.
//!
//! Persistence decision (documented): the disable cause is tracked in-process
//! while enablement and the last-enablement instant are persisted. The
//! in-memory bootstrap storage has no cause column; a restart forgets whether
//! a disable was manual or credential-latched, degrading the cause label to
//! `manual` — safe because the latch's protective effect (the key stays
//! disabled) lives in storage. The durable cause column is a storage-contract
//! extension deferred to the persistent-adapter wave.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use ocp_internal_api::{
    AuthoritativeKeyWire, DisableCauseWire, FailureClassWire, KeyMaterial, PoolSyncRequest,
    PoolSyncResponse, RuntimeKeyStatusWire,
};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StorageError, StoredUpstreamKey};

use crate::error::AccountError;

/// Last-known runtime pool state reported by the proxy, for console rendering.
///
/// Interior mutability is a `Mutex` held only for trivially non-blocking map
/// operations, never across an await; same bootstrap exception as the
/// in-memory storage adapter. Cloning shares one registry so the sync writer
/// and admin inspector observe the same owner state.
#[derive(Clone)]
pub struct RuntimeRegistry {
    statuses: Arc<Mutex<HashMap<String, RuntimeKeyStatusWire>>>,
    causes: Arc<Mutex<HashMap<String, u64>>>,
    authoritative: Arc<Mutex<BTreeMap<String, bool>>>,
}

impl RuntimeRegistry {
    /// Creates an empty runtime registry.
    pub fn new() -> Self {
        Self {
            statuses: Arc::new(Mutex::new(HashMap::new())),
            causes: Arc::new(Mutex::new(HashMap::new())),
            authoritative: Arc::new(Mutex::new(BTreeMap::new())),
        }
    }

    /// Returns the last-known runtime status of one key, when reported.
    pub fn status(&self, key_id: &str) -> Option<RuntimeKeyStatusWire> {
        self.statuses.lock().ok()?.get(key_id).cloned()
    }

    /// Returns authoritative key ids and enablement seen in the latest sync.
    pub(crate) fn authoritative_entries(&self) -> Vec<(String, bool)> {
        self.authoritative
            .lock()
            .map(|keys| {
                keys.iter()
                    .map(|(id, enabled)| (id.clone(), *enabled))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Returns the observation instant of the remembered invalid-credential latch.
    pub(crate) fn invalid_latch(&self, key_id: &str) -> Option<u64> {
        self.causes.lock().ok()?.get(key_id).copied()
    }

    fn record_report(&self, report: &RuntimeKeyStatusWire) {
        if let Ok(mut statuses) = self.statuses.lock() {
            statuses.insert(report.key_id().to_owned(), report.clone());
        }
    }

    fn latch_invalid_credential(&self, key_id: &str, observed_at_unix: u64) {
        if let Ok(mut causes) = self.causes.lock() {
            causes.insert(key_id.to_owned(), observed_at_unix);
        }
    }

    fn clear_latch(&self, key_id: &str) {
        if let Ok(mut causes) = self.causes.lock() {
            causes.remove(key_id);
        }
    }

    fn record_authoritative(&self, stored: &[StoredUpstreamKey]) {
        if let Ok(mut authoritative) = self.authoritative.lock() {
            authoritative.clear();
            for key in stored {
                authoritative.insert(key.id().as_str().to_owned(), key.enabled());
            }
        }
    }
}

impl Default for RuntimeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

/// Applies one sync round: records reports, latches invalid credentials, and
/// answers the authoritative key set.
///
/// The epoch rule is the recovery invariant of spec rule 5: a failure report
/// latches only when its proxy-side observation instant is strictly newer
/// than storage's last enablement instant. Therefore a report generated
/// before an admin re-enable cannot re-disable the key after that re-enable,
/// while a genuinely new invalid-credential observation after re-enable still
/// latches. `now_unix` is the account service's mutation instant for latch
/// writes; tests inject it through the core clock.
pub async fn sync<S>(
    storage: &S,
    registry: &RuntimeRegistry,
    request: &PoolSyncRequest,
    now_unix: u64,
) -> Result<PoolSyncResponse, AccountError>
where
    S: KeyPoolStore,
{
    let before = storage.list_upstream_keys().await?;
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
        let Some(stored) = before
            .iter()
            .find(|key| key.id().as_str() == report.key_id())
        else {
            continue;
        };
        if observed_at <= stored.last_enabled_at_unix() {
            tracing::info!(
                key_id = report.key_id(),
                observed_at,
                last_enabled_at = stored.last_enabled_at_unix(),
                "stale invalid-credential report ignored"
            );
            continue;
        }
        let id = KeyId::new(report.key_id());
        match storage.set_upstream_key_enabled(&id, false, now_unix).await {
            Ok(()) => registry.latch_invalid_credential(report.key_id(), observed_at),
            Err(StorageError::NotFound) => {}
            Err(other) => return Err(AccountError::from(other)),
        }
    }

    let mut stored = storage.list_upstream_keys().await?;
    stored.sort_by(|a, b| a.id().cmp(b.id()));
    registry.record_authoritative(&stored);
    let keys = stored
        .iter()
        .map(|key| {
            let key_id = key.id().as_str().to_owned();
            let enabled = key.enabled();
            let latched = registry.invalid_latch(&key_id).is_some();
            let current_report = request
                .keys()
                .iter()
                .find(|report| report.key_id() == key_id);
            let mut clear_invalid_credential = false;
            let cause = if enabled {
                if latched {
                    let proxy_still_reports_invalid = current_report.is_some_and(|report| {
                        report.last_failure() == Some(FailureClassWire::InvalidCredential)
                    });
                    if current_report.is_some() && !proxy_still_reports_invalid {
                        // Recovery completed: the proxy no longer carries the
                        // runtime latch, so the account-side recovery signal
                        // can retire. Absent reports keep the signal pending;
                        // repeating it is idempotent and covers lost responses.
                        registry.clear_latch(&key_id);
                    } else {
                        clear_invalid_credential = true;
                    }
                }
                None
            } else if latched {
                Some(DisableCauseWire::InvalidCredential)
            } else {
                Some(DisableCauseWire::Manual)
            };
            AuthoritativeKeyWire::new(
                key_id,
                KeyMaterial::new(key.secret().expose().to_owned()),
                enabled,
                cause,
            )
            .with_clear_invalid_credential(clear_invalid_credential)
        })
        .collect();
    Ok(PoolSyncResponse::new(keys))
}

#[cfg(test)]
mod tests;
