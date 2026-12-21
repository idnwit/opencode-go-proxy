use std::collections::HashSet;

use ocp_kernel_keypool::{DisableReason, KeyId};
use ocp_storage_contract::{KeyPoolStore, StorageError, StoredUpstreamKey, UpstreamKeySecret};
use toasty::Transaction;

use crate::{SqlStorage, codec, error::map_error, models::UpstreamKeyRow, storage::begin_tx};

fn key_from_row(row: UpstreamKeyRow) -> Result<StoredUpstreamKey, StorageError> {
    let cause = codec::decode_disable_cause(row.enabled, row.disable_cause.as_deref())?;
    Ok(StoredUpstreamKey::new(
        KeyId::new(row.id),
        UpstreamKeySecret::new(row.secret),
        row.enabled,
        row.created_at_unix,
    )
    .with_provider(row.provider)
    .with_config_json(row.config_json)
    .with_free_models_enabled(row.free_models_enabled)
    .with_trace_enabled(row.trace_enabled)
    .with_last_enabled_at_unix(row.last_enabled_at_unix)
    .with_disable_cause(cause))
}

fn encoded_cause(cause: Option<DisableReason>) -> Option<String> {
    codec::encode_disable_cause(cause).map(str::to_owned)
}

/// Validates unique ids and secrets inside the batch and against original rows.
async fn validate_batch(
    tx: &mut Transaction<'_>,
    keys: &[StoredUpstreamKey],
) -> Result<(), StorageError> {
    let mut ids = HashSet::new();
    let mut secrets = HashSet::new();
    for key in keys {
        if !ids.insert(key.id().as_str()) || !secrets.insert(key.secret().expose()) {
            return Err(StorageError::Conflict);
        }
        let duplicate = UpstreamKeyRow::filter_by_secret(key.secret().expose())
            .first()
            .exec(&mut *tx)
            .await
            .map_err(map_error)?;
        if duplicate.is_some_and(|row| row.id != key.id().as_str()) {
            return Err(StorageError::Conflict);
        }
    }
    Ok(())
}

/// Writes one validated key record inside the caller's transaction.
async fn write_key(tx: &mut Transaction<'_>, key: &StoredUpstreamKey) -> Result<(), StorageError> {
    let secret = key.secret().expose();
    let existing = UpstreamKeyRow::filter_by_id(key.id().as_str())
        .first()
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    match existing {
        Some(mut row) => {
            row.update()
                .secret(secret)
                .provider(key.provider())
                .config_json(key.config_json().map(str::to_owned))
                .enabled(key.enabled())
                .free_models_enabled(key.free_models_enabled())
                .trace_enabled(key.trace_enabled())
                .created_at_unix(key.created_at_unix())
                .last_enabled_at_unix(key.last_enabled_at_unix())
                .disable_cause(encoded_cause(key.disable_cause()))
                .exec(&mut *tx)
                .await
                .map_err(map_error)?;
        }
        None => {
            UpstreamKeyRow::create()
                .id(key.id().as_str())
                .secret(secret)
                .provider(key.provider())
                .config_json(key.config_json().map(str::to_owned))
                .enabled(key.enabled())
                .free_models_enabled(key.free_models_enabled())
                .trace_enabled(key.trace_enabled())
                .created_at_unix(key.created_at_unix())
                .last_enabled_at_unix(key.last_enabled_at_unix())
                .disable_cause(encoded_cause(key.disable_cause()))
                .exec(&mut *tx)
                .await
                .map_err(map_error)?;
        }
    }
    Ok(())
}

impl KeyPoolStore for SqlStorage {
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError> {
        let mut db = self.db();
        let mut rows = UpstreamKeyRow::all()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        rows.sort_by(|left, right| left.id.cmp(&right.id));
        rows.into_iter().map(key_from_row).collect()
    }

    async fn upsert_upstream_key(&self, key: &StoredUpstreamKey) -> Result<(), StorageError> {
        self.upsert_upstream_keys(std::slice::from_ref(key)).await
    }

    async fn upsert_upstream_keys(&self, keys: &[StoredUpstreamKey]) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        validate_batch(&mut tx, keys).await?;
        for key in keys {
            write_key(&mut tx, key).await?;
        }
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
        now_unix: u64,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = UpstreamKeyRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        let last_enabled_at_unix = if enabled {
            now_unix
        } else {
            row.last_enabled_at_unix
        };
        let cause = if enabled {
            None
        } else {
            Some(DisableReason::Manual)
        };
        row.update()
            .enabled(enabled)
            .last_enabled_at_unix(last_enabled_at_unix)
            .disable_cause(encoded_cause(cause))
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn set_upstream_key_free_models_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = UpstreamKeyRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .free_models_enabled(enabled)
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn set_upstream_key_trace_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = UpstreamKeyRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        row.update()
            .trace_enabled(enabled)
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn latch_invalid_credential(
        &self,
        id: &KeyId,
        observed_at_unix: u64,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = UpstreamKeyRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        let Some(mut row) = existing else {
            return Err(StorageError::NotFound);
        };
        if !row.enabled || observed_at_unix <= row.last_enabled_at_unix {
            return Ok(());
        }
        row.update()
            .enabled(false)
            .disable_cause(encoded_cause(Some(DisableReason::InvalidCredential)))
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn delete_upstream_key(&self, id: &KeyId) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = UpstreamKeyRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        if existing.is_none() {
            return Err(StorageError::NotFound);
        }
        UpstreamKeyRow::filter_by_id(id.as_str())
            .delete()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use ocp_storage_contract::StorageError;

    async fn corrupt(storage: &SqlStorage, sql: &str) {
        let mut db = storage.db();
        toasty::sql::query(sql)
            .exec(&mut db)
            .await
            .expect("raw corrupting update");
    }

    #[tokio::test]
    async fn corrupt_disable_cause_fails_closed_as_unavailable() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        let key = StoredUpstreamKey::new(
            KeyId::new("alpha"),
            UpstreamKeySecret::new("secret-alpha".to_owned()),
            true,
            1_000,
        );
        storage.upsert_upstream_key(&key).await.expect("seed key");
        corrupt(
            &storage,
            "UPDATE upstream_keys SET disable_cause = 'manual' WHERE id = 'alpha'",
        )
        .await;
        let enabled_with_cause = storage.list_upstream_keys().await;
        assert!(
            matches!(enabled_with_cause, Err(StorageError::Unavailable)),
            "case=enabled-with-cause"
        );

        let storage = SqlStorage::in_memory().await.expect("schema");
        let disabled = StoredUpstreamKey::new(
            KeyId::new("beta"),
            UpstreamKeySecret::new("secret-beta".to_owned()),
            false,
            1_000,
        );
        storage
            .upsert_upstream_key(&disabled)
            .await
            .expect("seed key");
        corrupt(
            &storage,
            "UPDATE upstream_keys SET disable_cause = 'mystery' WHERE id = 'beta'",
        )
        .await;
        let unknown = storage.list_upstream_keys().await;
        assert!(
            matches!(unknown, Err(StorageError::Unavailable)),
            "case=unknown-disable-cause"
        );
    }
}
