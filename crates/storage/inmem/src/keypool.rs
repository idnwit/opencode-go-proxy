//! `KeyPoolStore` implementation: upstream key records in deterministic order.

use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StorageError, StoredUpstreamKey};

use crate::{InMemoryStorage, rebuild};

impl KeyPoolStore for InMemoryStorage {
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError> {
        let state = self.read()?;
        Ok(state
            .upstream_keys
            .values()
            .map(rebuild::upstream_key)
            .collect())
    }

    async fn upsert_upstream_key(&self, key: &StoredUpstreamKey) -> Result<(), StorageError> {
        let copy = rebuild::upstream_key(key);
        let mut state = self.write()?;
        // Secret uniqueness is enforced inside the same critical section as
        // the insert (single storage owner), so concurrent additions of one
        // credential under different ids cannot both succeed — the console
        // and machine-admin pre-checks are race-prone by construction.
        let duplicate_secret = state.upstream_keys.values().any(|existing| {
            existing.id() != copy.id() && existing.secret().expose() == copy.secret().expose()
        });
        if duplicate_secret {
            return Err(StorageError::Conflict);
        }
        state.upstream_keys.insert(copy.id().clone(), copy);
        Ok(())
    }

    async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
        now_unix: u64,
    ) -> Result<(), StorageError> {
        let mut state = self.write()?;
        let existing = state.upstream_keys.get(id).ok_or(StorageError::NotFound)?;
        let copy = rebuild::upstream_key(existing);
        let last_enabled = if enabled {
            now_unix
        } else {
            copy.last_enabled_at_unix()
        };
        let updated = StoredUpstreamKey::new(
            copy.id().clone(),
            ocp_storage_contract::UpstreamKeySecret::new(copy.secret().expose().to_owned()),
            enabled,
            copy.created_at_unix(),
        )
        .with_last_enabled_at_unix(last_enabled);
        state.upstream_keys.insert(id.clone(), updated);
        Ok(())
    }
}
