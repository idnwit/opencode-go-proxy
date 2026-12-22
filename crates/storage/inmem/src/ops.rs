//! `OpsCheckpointStore` implementation over in-memory maps.
//!
//! Batch dedupe, sample merges, and checkpoint upserts share one write
//! critical section, so the checkpoint-plus-ingest atomicity of
//! `docs/specs/core/06-account-service.md` sync rule 3 holds trivially.
//! Durability is out of scope for the in-memory adapter by construction.

use ocp_metrics_engine::IngestPoint;
use ocp_storage_contract::{OpsCheckpoint, OpsCheckpointStore, StorageError};

use crate::{InMemoryStorage, timeseries::stage_batch};

impl OpsCheckpointStore for InMemoryStorage {
    async fn load_ops_checkpoints(&self) -> Result<Vec<OpsCheckpoint>, StorageError> {
        self.read(|state| {
            Ok(state
                .ops_checkpoints
                .iter()
                .map(|(key_id, (boot_id, payload))| {
                    OpsCheckpoint::new(key_id.clone(), boot_id.clone(), payload.clone())
                })
                .collect())
        })
    }

    async fn ingest_ops_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
        checkpoints: &[OpsCheckpoint],
    ) -> Result<bool, StorageError> {
        self.write(|state| {
            if state.ts_batches.contains_key(batch_id) {
                return Ok(false);
            }
            let staged = stage_batch(state, points)?;
            for (canonical, series) in staged.series {
                state.ts_series.entry(canonical).or_insert(series);
            }
            for (key, value) in staged.samples {
                state.ts_samples.insert(key, value);
            }
            state.ts_batches.insert(batch_id.to_owned(), now_unix_s);
            for checkpoint in checkpoints {
                state.ops_checkpoints.insert(
                    checkpoint.key_id().to_owned(),
                    (
                        checkpoint.boot_id().to_owned(),
                        checkpoint.payload().to_owned(),
                    ),
                );
            }
            Ok(true)
        })
    }
}
