//! `POST /internal/pool/sync`: runtime reports in, authoritative key set out.
//!
//! `docs/specs/core/06-account-service.md` pool-sync rules: the proxy reports
//! per-key runtime state and meter snapshots; the account service records
//! them as last-known, applies the invalid-credential latch, and answers the
//! full authoritative key set including key material and operator enablement.
//!
//! Disable-cause ownership per the spec:
//! - operator disable is account-service authoritative: storage enablement.
//! - invalid-credential disable is latched: the proxy reports it, the account
//!   service disables the key in storage and remembers the cause; sync never
//!   resurrects the key because storage is authoritative and nothing but an
//!   explicit admin re-enable flips it back.
//! - cooldown is purely proxy runtime state: recorded for rendering, never
//!   part of the authoritative response.
//!
//! Persistence decision (documented): the disable cause is tracked in-process
//! while the enablement itself is persisted. The in-memory bootstrap storage
//! has no cause column; a restart forgets whether a disable was manual or
//! credential-latched, degrading the cause label to `manual` — safe because
//! the latch's protective effect (the key stays disabled) lives in storage.
//! The durable cause column is a storage-contract extension deferred to the
//! persistent-adapter wave.

use std::collections::HashMap;
use std::sync::Mutex;

use ocp_internal_api::{
    AuthoritativeKeyWire, DisableCauseWire, FailureClassWire, KeyMaterial, PoolSyncRequest,
    PoolSyncResponse, RuntimeKeyStatusWire,
};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StorageError};

use crate::error::AccountError;

/// Last-known runtime pool state reported by the proxy, for console rendering.
///
/// Interior mutability is a `Mutex` held only for trivially non-blocking map
/// operations, never across an await; same bootstrap exception as the
/// in-memory storage adapter.
pub struct RuntimeRegistry {
    statuses: Mutex<HashMap<String, RuntimeKeyStatusWire>>,
    causes: Mutex<HashMap<String, DisableCauseWire>>,
}

impl RuntimeRegistry {
    /// Creates an empty runtime registry.
    pub fn new() -> Self {
        Self {
            statuses: Mutex::new(HashMap::new()),
            causes: Mutex::new(HashMap::new()),
        }
    }

    /// Returns the last-known runtime status of one key, when reported.
    pub fn status(&self, key_id: &str) -> Option<RuntimeKeyStatusWire> {
        self.statuses.lock().ok()?.get(key_id).cloned()
    }

    /// Returns the remembered invalid-credential latch for one key.
    fn latched(&self, key_id: &str) -> bool {
        self.causes
            .lock()
            .map(|causes| causes.get(key_id) == Some(&DisableCauseWire::InvalidCredential))
            .unwrap_or(false)
    }

    fn record_report(&self, report: &RuntimeKeyStatusWire) {
        if let Ok(mut statuses) = self.statuses.lock() {
            statuses.insert(report.key_id().to_owned(), report.clone());
        }
    }

    fn latch_invalid_credential(&self, key_id: &str) {
        if let Ok(mut causes) = self.causes.lock() {
            causes.insert(key_id.to_owned(), DisableCauseWire::InvalidCredential);
        }
    }

    fn clear_latch(&self, key_id: &str) {
        if let Ok(mut causes) = self.causes.lock() {
            causes.remove(key_id);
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
/// The latch write goes through the storage port, so a disabled key never
/// resurrects: the authoritative response is built from storage enablement,
/// and only an explicit admin re-enable changes storage. Runtime reports for
/// keys the storage does not know are recorded but never latch — unknown key
/// writes fail `NotFound` and are skipped.
pub async fn sync<S>(
    storage: &S,
    registry: &RuntimeRegistry,
    request: &PoolSyncRequest,
) -> Result<PoolSyncResponse, AccountError>
where
    S: KeyPoolStore,
{
    for report in request.keys() {
        registry.record_report(report);
        if report.last_failure() == Some(FailureClassWire::InvalidCredential) {
            let id = KeyId::new(report.key_id());
            match storage.set_upstream_key_enabled(&id, false).await {
                Ok(()) => registry.latch_invalid_credential(report.key_id()),
                Err(StorageError::NotFound) => {}
                Err(other) => return Err(AccountError::from(other)),
            }
        }
    }
    let mut stored = storage.list_upstream_keys().await?;
    stored.sort_by(|a, b| a.id().cmp(b.id()));
    let keys = stored
        .iter()
        .map(|key| {
            let key_id = key.id().as_str().to_owned();
            let enabled = key.enabled();
            let cause = if enabled {
                // An enabled key carries no cause; an explicit admin
                // re-enable is the only path here, and it clears the latch.
                registry.clear_latch(&key_id);
                None
            } else if registry.latched(&key_id) {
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
        })
        .collect();
    Ok(PoolSyncResponse::new(keys))
}

#[cfg(test)]
mod tests;
