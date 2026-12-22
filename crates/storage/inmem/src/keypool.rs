//! `KeyPoolStore` implementation: upstream key records in deterministic order.

use std::collections::HashSet;

use ocp_kernel_keypool::{DisableReason, KeyId};
use ocp_storage_contract::{KeyPoolStore, StorageError, StoredUpstreamKey, UpstreamKeySecret};

use crate::{InMemoryStorage, rebuild, state::State};

/// Inserts every key, or none when an id or secret is not unique.
fn insert_unique_keys(
    state: &mut State,
    copies: Vec<StoredUpstreamKey>,
) -> Result<(), StorageError> {
    // Uniqueness checks run against original state inside the same write
    // lock, before any insert, so conflicts mutate nothing atomically.
    let mut ids = HashSet::new();
    let mut secrets = HashSet::new();
    for key in &copies {
        if !ids.insert(key.id().as_str()) || !secrets.insert(key.secret().expose()) {
            return Err(StorageError::Conflict);
        }
        let duplicate = state.upstream_keys.values().any(|existing| {
            existing.id() != key.id() && existing.secret().expose() == key.secret().expose()
        });
        if duplicate {
            return Err(StorageError::Conflict);
        }
    }
    for copy in copies {
        state.upstream_keys.insert(copy.id().clone(), copy);
    }
    Ok(())
}

impl KeyPoolStore for InMemoryStorage {
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError> {
        self.read(|state| {
            Ok(state
                .upstream_keys
                .values()
                .map(rebuild::upstream_key)
                .collect())
        })
    }

    async fn upsert_upstream_key(&self, key: &StoredUpstreamKey) -> Result<(), StorageError> {
        self.upsert_upstream_keys(std::slice::from_ref(key)).await
    }

    async fn upsert_upstream_keys(&self, keys: &[StoredUpstreamKey]) -> Result<(), StorageError> {
        let copies: Vec<StoredUpstreamKey> = keys.iter().map(rebuild::upstream_key).collect();
        self.write(|state| insert_unique_keys(state, copies))
    }

    async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
        now_unix: u64,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.upstream_keys.get(id).ok_or(StorageError::NotFound)?;
            let copy = rebuild::upstream_key(existing);
            let last_enabled = if enabled {
                now_unix
            } else {
                copy.last_enabled_at_unix()
            };
            let cause = if enabled {
                None
            } else {
                Some(DisableReason::Manual)
            };
            let updated = StoredUpstreamKey::new(
                copy.id().clone(),
                UpstreamKeySecret::new(copy.secret().expose().to_owned()),
                enabled,
                copy.created_at_unix(),
            )
            .with_provider(copy.provider().to_owned())
            .with_config_json(copy.config_json().map(str::to_owned))
            .with_free_models_enabled(copy.free_models_enabled())
            .with_trace_enabled(copy.trace_enabled())
            .with_last_enabled_at_unix(last_enabled)
            .with_disable_cause(cause);
            state.upstream_keys.insert(id.clone(), updated);
            Ok(())
        })
    }

    async fn set_upstream_key_free_models_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.upstream_keys.get(id).ok_or(StorageError::NotFound)?;
            let updated = rebuild::upstream_key(existing).with_free_models_enabled(enabled);
            state.upstream_keys.insert(id.clone(), updated);
            Ok(())
        })
    }

    async fn set_upstream_key_trace_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.upstream_keys.get(id).ok_or(StorageError::NotFound)?;
            let updated = rebuild::upstream_key(existing).with_trace_enabled(enabled);
            state.upstream_keys.insert(id.clone(), updated);
            Ok(())
        })
    }

    async fn latch_invalid_credential(
        &self,
        id: &KeyId,
        observed_at_unix: u64,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            let existing = state.upstream_keys.get(id).ok_or(StorageError::NotFound)?;
            let copy = rebuild::upstream_key(existing);
            if !copy.enabled() || observed_at_unix <= copy.last_enabled_at_unix() {
                return Ok(());
            }
            let updated = StoredUpstreamKey::new(
                copy.id().clone(),
                UpstreamKeySecret::new(copy.secret().expose().to_owned()),
                false,
                copy.created_at_unix(),
            )
            .with_provider(copy.provider().to_owned())
            .with_config_json(copy.config_json().map(str::to_owned))
            .with_free_models_enabled(copy.free_models_enabled())
            .with_trace_enabled(copy.trace_enabled())
            .with_last_enabled_at_unix(copy.last_enabled_at_unix())
            .with_disable_cause(Some(DisableReason::InvalidCredential));
            state.upstream_keys.insert(id.clone(), updated);
            Ok(())
        })
    }

    async fn delete_upstream_key(&self, id: &KeyId) -> Result<(), StorageError> {
        self.write(|state| {
            state
                .upstream_keys
                .remove(id)
                .ok_or(StorageError::NotFound)?;
            Ok(())
        })
    }
}
