//! Periodic time-series compaction and pruning loop for the console service.

use std::time::Duration;

use ocp_kernel_timeseries::RetentionPolicy;
use ocp_storage_contract::TimeSeriesStore;
use tokio::time::MissedTickBehavior;

use crate::system::now_unix_seconds;

/// Executes a single time-series compaction and pruning pass.
///
/// Logs summary counters at info level when work was performed, and warns
/// without panicking if the storage backend returns an error.
pub(crate) async fn run_compaction_once<S>(
    storage: &S,
    now_unix_s: u64,
    policy: &RetentionPolicy,
    batch_ttl_s: u64,
) where
    S: TimeSeriesStore,
{
    match storage
        .compact_and_prune(now_unix_s, policy, batch_ttl_s)
        .await
    {
        Ok(report) => {
            if report.rolled_up > 0 || report.pruned_samples > 0 || report.pruned_batches > 0 {
                tracing::info!(
                    rolled_up = report.rolled_up,
                    pruned_samples = report.pruned_samples,
                    pruned_batches = report.pruned_batches,
                    "time-series compaction completed"
                );
            }
        }
        Err(error) => {
            tracing::warn!(code = error.code(), "time-series compaction failed");
        }
    }
}

/// Spawns the periodic time-series compaction task on the current Tokio runtime.
pub(crate) fn spawn_ts_compaction<S>(
    storage: S,
    interval: Duration,
    policy: RetentionPolicy,
    batch_ttl_s: u64,
) -> tokio::task::JoinHandle<()>
where
    S: TimeSeriesStore + Send + Sync + 'static,
{
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(interval);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // `tokio::time::interval` fires an immediate zero-delay first tick;
        // consume it once before entering the loop so boot does not run
        // compaction immediately before serving starts.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            run_compaction_once(&storage, now_unix_seconds(), &policy, batch_ttl_s).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use ocp_kernel_timeseries::{
        CompactionReport, IngestPoint, RangeQuery, RetentionPolicy, TimeSeriesStream,
    };
    use ocp_storage_contract::{StorageError, TimeSeriesStore};
    use tokio::sync::{Mutex, Notify};

    use super::{run_compaction_once, spawn_ts_compaction};

    #[derive(Clone)]
    struct MockTimeSeriesStore {
        calls: Arc<AtomicUsize>,
        recorded: Arc<Mutex<Vec<(u64, RetentionPolicy, u64)>>>,
        notify: Arc<Notify>,
        report: CompactionReport,
        fail: bool,
    }

    impl MockTimeSeriesStore {
        fn ok(report: CompactionReport) -> Self {
            Self {
                calls: Arc::new(AtomicUsize::new(0)),
                recorded: Arc::new(Mutex::new(Vec::new())),
                notify: Arc::new(Notify::new()),
                report,
                fail: false,
            }
        }

        fn failing() -> Self {
            Self {
                calls: Arc::new(AtomicUsize::new(0)),
                recorded: Arc::new(Mutex::new(Vec::new())),
                notify: Arc::new(Notify::new()),
                report: CompactionReport::default(),
                fail: true,
            }
        }
    }

    impl TimeSeriesStore for MockTimeSeriesStore {
        async fn ingest_batch(
            &self,
            _batch_id: &str,
            _now_unix_s: u64,
            _points: &[IngestPoint],
        ) -> Result<bool, StorageError> {
            Ok(true)
        }

        async fn query_range(
            &self,
            _query: &RangeQuery,
        ) -> Result<Vec<TimeSeriesStream>, StorageError> {
            Ok(Vec::new())
        }

        async fn compact_and_prune(
            &self,
            now_unix_s: u64,
            policy: &RetentionPolicy,
            batch_ttl_s: u64,
        ) -> Result<CompactionReport, StorageError> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.recorded
                .lock()
                .await
                .push((now_unix_s, policy.clone(), batch_ttl_s));
            self.notify.notify_waiters();
            if self.fail {
                Err(StorageError::Unavailable)
            } else {
                Ok(self.report)
            }
        }
    }

    #[tokio::test]
    async fn run_compaction_once_invokes_store_and_handles_errors() {
        let policy = RetentionPolicy::default();
        let store = MockTimeSeriesStore::ok(CompactionReport {
            rolled_up: 3,
            pruned_samples: 2,
            pruned_batches: 1,
        });
        run_compaction_once(&store, 1_700_000_000, &policy, 86_400).await;
        assert_eq!(store.calls.load(Ordering::SeqCst), 1);
        let recorded = store.recorded.lock().await;
        assert_eq!(
            recorded.as_slice(),
            &[(1_700_000_000, policy.clone(), 86_400)]
        );

        let failing_store = MockTimeSeriesStore::failing();
        run_compaction_once(&failing_store, 1_700_000_010, &policy, 3_600).await;
        assert_eq!(failing_store.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn spawn_ts_compaction_runs_on_ticks_and_aborts_cleanly() {
        let store = MockTimeSeriesStore::ok(CompactionReport {
            rolled_up: 1,
            pruned_samples: 0,
            pruned_batches: 0,
        });
        let notify = Arc::clone(&store.notify);
        let handle = spawn_ts_compaction(
            store.clone(),
            Duration::from_millis(10),
            RetentionPolicy::default(),
            7 * 86_400,
        );

        tokio::time::timeout(Duration::from_secs(2), notify.notified())
            .await
            .expect("compaction loop should tick within timeout");
        assert!(store.calls.load(Ordering::SeqCst) >= 1);

        handle.abort();
        let join_err = handle
            .await
            .expect_err("aborted compaction task should return JoinError");
        assert!(join_err.is_cancelled());
    }
}
