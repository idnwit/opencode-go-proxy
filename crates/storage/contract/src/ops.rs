//! Pool-key ops-counter checkpoint persistence and atomic ops-batch
//! ingestion port of `docs/specs/core/06-account-service.md` sync rule 3.
//!
//! The console stores one durable checkpoint per upstream key: the proxy
//! `boot_id` plus an opaque payload snapshot of the last-seen cumulative
//! counter values. Deltas between successive reports feed the time-series
//! store. Checkpoint persistence and point ingestion apply inside one
//! storage transaction or critical section, so a console crash cannot
//! double-count an already-ingested delta after restart.

use std::future::Future;

use ocp_metrics_engine::IngestPoint;

use crate::StorageError;

/// Durable last-seen cumulative-counter checkpoint of one upstream key.
///
/// The payload is opaque to storage: the account core owns its encoding so
/// the wire schema can evolve without a storage migration. `boot_id`
/// separates because restart detection must never depend on payload shape.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpsCheckpoint {
    key_id: String,
    boot_id: String,
    payload: String,
}

impl OpsCheckpoint {
    /// Creates one checkpoint record.
    pub fn new(key_id: String, boot_id: String, payload: String) -> Self {
        Self {
            key_id,
            boot_id,
            payload,
        }
    }

    /// Returns the opaque upstream key id.
    pub fn key_id(&self) -> &str {
        &self.key_id
    }
    /// Returns the proxy boot id the cumulative values belong to.
    pub fn boot_id(&self) -> &str {
        &self.boot_id
    }
    /// Returns the opaque encoded last-seen cumulative counter snapshot.
    pub fn payload(&self) -> &str {
        &self.payload
    }
}

/// Ops-checkpoint persistence and atomic ops-batch ingestion port.
pub trait OpsCheckpointStore {
    /// Loads every stored ops checkpoint in deterministic key order.
    fn load_ops_checkpoints(
        &self,
    ) -> impl Future<Output = Result<Vec<OpsCheckpoint>, StorageError>> + Send;

    /// Atomically ingests time-series points and replaces checkpoints.
    ///
    /// Batch dedupe, sample merges, and checkpoint upserts apply in one
    /// transaction or critical section: a crash either applies everything
    /// or nothing, so a recomputed delta can never double-count after
    /// restart. Returns `Ok(true)` if `batch_id` was newly applied, or
    /// `Ok(false)` if it was already applied — in which case neither the
    /// points nor the checkpoints mutate.
    fn ingest_ops_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
        checkpoints: &[OpsCheckpoint],
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;
}
