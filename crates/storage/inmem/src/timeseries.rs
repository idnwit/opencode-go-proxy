use ocp_kernel_timeseries::{
    CompactionReport, IngestPoint, RangeQuery, RetentionPolicy, TimeSeriesStream,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};

use crate::InMemoryStorage;

impl TimeSeriesStore for InMemoryStorage {
    async fn ingest_batch(
        &self,
        _batch_id: &str,
        _now_unix_s: u64,
        _points: &[IngestPoint],
    ) -> Result<bool, StorageError> {
        // TODO(timeseries): implement in Phase 2
        Err(StorageError::Unavailable)
    }

    async fn query_range(
        &self,
        _query: &RangeQuery,
    ) -> Result<Vec<TimeSeriesStream>, StorageError> {
        // TODO(timeseries): implement in Phase 2
        Err(StorageError::Unavailable)
    }

    async fn compact_and_prune(
        &self,
        _now_unix_s: u64,
        _policy: &RetentionPolicy,
        _batch_ttl_s: u64,
    ) -> Result<CompactionReport, StorageError> {
        // TODO(timeseries): implement in Phase 2
        Err(StorageError::Unavailable)
    }
}
