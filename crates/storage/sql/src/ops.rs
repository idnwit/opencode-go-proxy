//! `OpsCheckpointStore` implementation over the SQL backends.
//!
//! Points and checkpoints commit in one transaction: the batch dedupe row,
//! the merged samples, and the checkpoint upserts either all land or none
//! do, so a console crash mid-round cannot double-count an ingested delta
//! after restart (`docs/specs/core/06-account-service.md` sync rule 3).

use ocp_metrics_engine::IngestPoint;
use ocp_storage_contract::{OpsCheckpoint, OpsCheckpointStore, StorageError};

use crate::{
    SqlStorage, error::map_error, models::OpsCheckpointRow, row_lock::MAX_WRITE_ATTEMPTS,
    storage::begin_tx, timeseries::ingest_batch_tx,
};

impl OpsCheckpointStore for SqlStorage {
    async fn load_ops_checkpoints(&self) -> Result<Vec<OpsCheckpoint>, StorageError> {
        let mut db = self.db();
        let mut rows = OpsCheckpointRow::all()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        rows.sort_by(|left, right| left.key_id.cmp(&right.key_id));
        Ok(rows
            .into_iter()
            .map(|row| OpsCheckpoint::new(row.key_id, row.boot_id, row.payload))
            .collect())
    }

    async fn ingest_ops_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
        checkpoints: &[OpsCheckpoint],
    ) -> Result<bool, StorageError> {
        for _ in 1..MAX_WRITE_ATTEMPTS {
            match self
                .try_ingest_ops_batch(batch_id, now_unix_s, points, checkpoints)
                .await
            {
                Err(StorageError::Conflict) => {}
                done => return done,
            }
        }
        self.try_ingest_ops_batch(batch_id, now_unix_s, points, checkpoints)
            .await
    }
}

impl SqlStorage {
    async fn try_ingest_ops_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
        checkpoints: &[OpsCheckpoint],
    ) -> Result<bool, StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let applied = ingest_batch_tx(&mut tx, batch_id, now_unix_s, points).await?;
        if !applied {
            tx.commit().await.map_err(map_error)?;
            return Ok(false);
        }
        for checkpoint in checkpoints {
            upsert_checkpoint(&mut tx, checkpoint).await?;
        }
        tx.commit().await.map_err(map_error)?;
        Ok(true)
    }
}

async fn upsert_checkpoint(
    tx: &mut dyn toasty::Executor,
    checkpoint: &OpsCheckpoint,
) -> Result<(), StorageError> {
    let existing = OpsCheckpointRow::filter_by_key_id(checkpoint.key_id())
        .first()
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    match existing {
        Some(mut row) => {
            row.update()
                .boot_id(checkpoint.boot_id())
                .payload(checkpoint.payload())
                .exec(&mut *tx)
                .await
                .map_err(map_error)?;
        }
        None => {
            OpsCheckpointRow::create()
                .key_id(checkpoint.key_id())
                .boot_id(checkpoint.boot_id())
                .payload(checkpoint.payload())
                .exec(&mut *tx)
                .await
                .map_err(map_error)?;
        }
    }
    Ok(())
}
