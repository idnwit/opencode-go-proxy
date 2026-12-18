use std::future::Future;

use ocp_kernel_timeseries::{
    CompactionReport, IngestPoint, RangeQuery, RetentionPolicy, TimeSeriesStream,
};

use crate::StorageError;

/// Prometheus-style time-series metrics persistence and compaction port.
pub trait TimeSeriesStore {
    /// Idempotently ingests pre-aggregated bucket points for `batch_id`.
    ///
    /// Returns `Ok(true)` if `batch_id` was newly applied, or `Ok(false)` if
    /// `batch_id` was already applied.
    fn ingest_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;

    /// Queries time-series streams matching `query` over its time span.
    fn query_range(
        &self,
        query: &RangeQuery,
    ) -> impl Future<Output = Result<Vec<TimeSeriesStream>, StorageError>> + Send;

    /// Rolls up closed finer buckets into coarser windows and prunes expired
    /// samples and batch deduplication entries.
    fn compact_and_prune(
        &self,
        now_unix_s: u64,
        policy: &RetentionPolicy,
        batch_ttl_s: u64,
    ) -> impl Future<Output = Result<CompactionReport, StorageError>> + Send;
}
