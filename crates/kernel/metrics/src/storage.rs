//! Persistence boundary for the metrics engine.
//!
//! `MetricsStorage` expresses exactly what the engine needs from durable
//! storage — nothing more. The engine owns all merge, alignment, compaction
//! scheduling, and query-planning decisions; implementations only store and
//! retrieve rows. The shape mirrors the proven SQL backend
//! (`crates/storage/sql/src/timeseries.rs`): series are cataloged by a stable
//! series id, samples are keyed `(resolution, bucket_start, series_id)`, and
//! batch deduplication rows carry a finite TTL.
//!
//! Transactionality contract:
//! - `ingest` of one batch (dedupe check + series upserts + sample upserts)
//!   must be atomic: either the whole batch applies or none of it does.
//! - One compaction step (scan + merge-upserts + deletes) must be atomic so a
//!   crash never double-counts a rolled-up bucket.

use std::future::Future;

use crate::query::IngestPoint;
use crate::resolution::Resolution;
use crate::types::{MetricName, SampleValue, SeriesKey};

/// A stored bucket sample row keyed by series id and bucket start.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredSample {
    /// Storage series identity (hash of the canonical series key).
    pub series_id: String,
    /// Aligned bucket start in Unix seconds.
    pub bucket_unix_s: u64,
    /// Merged sample value inside the bucket.
    pub value: SampleValue,
}

/// A cataloged series: storage identity plus the full canonical key.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredSeries {
    /// Storage series identity (hash of the canonical series key).
    pub series_id: String,
    /// Canonical series key (metric + labels).
    pub key: SeriesKey,
}

/// Persistence boundary consumed by the metrics engine.
///
/// Implementations adapt these primitives onto concrete backends (SQL rows,
/// in-memory maps, or a future toasty ORM model). The engine drives them in
/// three flows:
///
/// - ingest: `batch_applied` -> `upsert_series`/`merge_upsert_sample` ->
///   `record_batch`;
/// - compaction: for each [`crate::compaction::CompactionStep`]:
///   `read_samples_before` at the source resolution, fold with
///   [`crate::merge::merge_sample`], `merge_upsert_sample` into the target
///   resolution, `delete_sample` at the source;
/// - query: `scan_series` for the metric, filter by matchers, then
///   `scan_samples` inside the planned window.
pub trait MetricsStorage {
    /// Backend error type.
    type Error;

    /// Whether `batch_id` was already applied (dedupe check).
    fn batch_applied(
        &self,
        batch_id: &str,
    ) -> impl Future<Output = Result<bool, Self::Error>> + Send;

    /// Records `batch_id` as applied at `now_unix_s` with `point_count` points.
    fn record_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        point_count: u64,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Deletes batch dedupe records ingested at or before `cutoff_unix_s`;
    /// returns the number of rows pruned.
    fn prune_batches(
        &self,
        cutoff_unix_s: u64,
    ) -> impl Future<Output = Result<u64, Self::Error>> + Send;

    /// Catalogs `key` under `series_id` if not already present.
    fn upsert_series(
        &self,
        series_id: &str,
        key: &SeriesKey,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Lists all cataloged series for `metric`.
    fn scan_series(
        &self,
        metric: &MetricName,
    ) -> impl Future<Output = Result<Vec<StoredSeries>, Self::Error>> + Send;

    /// Upserts one bucket sample, merging with any existing row via
    /// [`crate::merge::merge_sample`] semantics (saturating, kind-checked).
    fn merge_upsert_sample(
        &self,
        resolution: Resolution,
        bucket_unix_s: u64,
        series_id: &str,
        value: &SampleValue,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;

    /// Reads all samples at `resolution` with `bucket_unix_s < cutoff_unix_s`
    /// (compaction scan of due buckets).
    fn read_samples_before(
        &self,
        resolution: Resolution,
        cutoff_unix_s: u64,
    ) -> impl Future<Output = Result<Vec<StoredSample>, Self::Error>> + Send;

    /// Reads all samples at `resolution` whose bucket start falls inside the
    /// half-open window `[from_unix_s, to_unix_s)` (range query scan).
    fn scan_samples(
        &self,
        resolution: Resolution,
        from_unix_s: u64,
        to_unix_s: u64,
    ) -> impl Future<Output = Result<Vec<StoredSample>, Self::Error>> + Send;

    /// Deletes one sample row after it has been compacted upward.
    fn delete_sample(
        &self,
        resolution: Resolution,
        bucket_unix_s: u64,
        series_id: &str,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send;
}

/// Pure pre-ingest fold: buckets raw ingested points down to minute-aligned
/// `(series_id-less) series x bucket` samples, merging duplicates within the
/// batch. Storage implementations apply the folded result row by row.
pub fn fold_ingest_points(
    points: &[IngestPoint],
) -> Result<Vec<(SeriesKey, u64, SampleValue)>, crate::types::TimeseriesError> {
    use std::collections::BTreeMap;

    use crate::merge::merge_sample;
    use crate::resolution::align_bucket_start;

    let mut series_order: BTreeMap<String, SeriesKey> = BTreeMap::new();
    let mut folded: BTreeMap<(String, u64), SampleValue> = BTreeMap::new();
    for point in points {
        let canonical = point.series.canonical_key();
        series_order
            .entry(canonical.clone())
            .or_insert_with(|| point.series.clone());
        let bucket = align_bucket_start(point.timestamp_unix_s, Resolution::Minute);
        match folded.get_mut(&(canonical.clone(), bucket)) {
            Some(existing) => {
                *existing = merge_sample(existing, &point.value)?;
            }
            None => {
                folded.insert((canonical, bucket), point.value.clone());
            }
        }
    }
    Ok(folded
        .into_iter()
        .map(|((canonical, bucket), value)| {
            (
                series_order.get(&canonical).expect("cataloged").clone(),
                bucket,
                value,
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Label, LabelSet, MetricName};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::task::{Wake, Waker};

    fn series(metric: &str) -> SeriesKey {
        SeriesKey::new(
            MetricName::new(metric).expect("metric"),
            LabelSet::new(vec![Label::new("provider", "p1").expect("label")]).expect("set"),
        )
    }

    #[test]
    fn fold_ingest_points_merges_same_minute_and_orders_deterministically() {
        let key = series("ocp_requests_total");
        let points = vec![
            IngestPoint {
                series: key.clone(),
                timestamp_unix_s: 125,
                value: SampleValue::Counter(4),
            },
            IngestPoint {
                series: key.clone(),
                timestamp_unix_s: 179,
                value: SampleValue::Counter(6),
            },
            IngestPoint {
                series: key,
                timestamp_unix_s: 240,
                value: SampleValue::Counter(1),
            },
        ];
        let folded = fold_ingest_points(&points).expect("fold");
        assert_eq!(folded.len(), 2);
        assert_eq!(folded[0].1, 120);
        assert_eq!(folded[0].2, SampleValue::Counter(10));
        assert_eq!(folded[1].1, 240);
        assert_eq!(folded[1].2, SampleValue::Counter(1));
    }

    // The `MetricsStorage` seam is the forward-looking persistence boundary
    // for the engine; this fake proves the contract is implementable and
    // every method is callable with the declared signatures.
    struct Noop;

    impl Wake for Noop {
        fn wake(self: Arc<Self>) {}
    }

    fn block_on<F: std::future::Future>(future: F) -> F::Output {
        let waker = Waker::from(Arc::new(Noop));
        let mut context = std::task::Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        loop {
            if let std::task::Poll::Ready(output) = future.as_mut().poll(&mut context) {
                return output;
            }
        }
    }

    #[derive(Default)]
    struct FakeStorage {
        calls: Mutex<Vec<String>>,
        samples: Mutex<Vec<StoredSample>>,
        series: Mutex<Vec<StoredSeries>>,
    }

    impl MetricsStorage for FakeStorage {
        type Error = crate::types::TimeseriesError;

        async fn batch_applied(&self, batch_id: &str) -> Result<bool, Self::Error> {
            self.calls
                .lock()
                .expect("lock")
                .push(format!("batch_applied:{batch_id}"));
            Ok(false)
        }

        async fn record_batch(
            &self,
            batch_id: &str,
            _now_unix_s: u64,
            point_count: u64,
        ) -> Result<(), Self::Error> {
            self.calls
                .lock()
                .expect("lock")
                .push(format!("record_batch:{batch_id}:{point_count}"));
            Ok(())
        }

        async fn prune_batches(&self, cutoff_unix_s: u64) -> Result<u64, Self::Error> {
            self.calls
                .lock()
                .expect("lock")
                .push(format!("prune_batches:{cutoff_unix_s}"));
            Ok(0)
        }

        async fn upsert_series(&self, series_id: &str, key: &SeriesKey) -> Result<(), Self::Error> {
            self.series.lock().expect("lock").push(StoredSeries {
                series_id: series_id.to_owned(),
                key: key.clone(),
            });
            Ok(())
        }

        async fn scan_series(&self, metric: &MetricName) -> Result<Vec<StoredSeries>, Self::Error> {
            let metric = metric.as_str().to_owned();
            Ok(self
                .series
                .lock()
                .expect("lock")
                .iter()
                .filter(|row| row.key.metric().as_str() == metric)
                .cloned()
                .collect())
        }

        async fn merge_upsert_sample(
            &self,
            _resolution: Resolution,
            bucket_unix_s: u64,
            series_id: &str,
            value: &SampleValue,
        ) -> Result<(), Self::Error> {
            self.samples.lock().expect("lock").push(StoredSample {
                series_id: series_id.to_owned(),
                bucket_unix_s,
                value: value.clone(),
            });
            Ok(())
        }

        async fn read_samples_before(
            &self,
            _resolution: Resolution,
            cutoff_unix_s: u64,
        ) -> Result<Vec<StoredSample>, Self::Error> {
            Ok(self
                .samples
                .lock()
                .expect("lock")
                .iter()
                .filter(|row| row.bucket_unix_s < cutoff_unix_s)
                .cloned()
                .collect())
        }

        async fn scan_samples(
            &self,
            _resolution: Resolution,
            from_unix_s: u64,
            to_unix_s: u64,
        ) -> Result<Vec<StoredSample>, Self::Error> {
            Ok(self
                .samples
                .lock()
                .expect("lock")
                .iter()
                .filter(|row| row.bucket_unix_s >= from_unix_s && row.bucket_unix_s < to_unix_s)
                .cloned()
                .collect())
        }

        async fn delete_sample(
            &self,
            _resolution: Resolution,
            bucket_unix_s: u64,
            series_id: &str,
        ) -> Result<(), Self::Error> {
            self.calls
                .lock()
                .expect("lock")
                .push(format!("delete_sample:{bucket_unix_s}:{series_id}"));
            Ok(())
        }
    }

    #[test]
    fn metrics_storage_contract_is_implementable_and_callable() {
        let storage = FakeStorage::default();
        let key = series("ocp_requests_total");

        assert_eq!(block_on(storage.batch_applied("b1")), Ok(false));
        block_on(storage.record_batch("b1", 1_700_000_000, 3)).expect("record");
        assert_eq!(block_on(storage.prune_batches(1_700_000_000)), Ok(0));
        block_on(storage.upsert_series("sid-1", &key)).expect("upsert");
        let cataloged = block_on(storage.scan_series(key.metric())).expect("scan");
        assert_eq!(cataloged.len(), 1);
        assert_eq!(cataloged[0].series_id, "sid-1");
        assert_eq!(cataloged[0].key, key);

        block_on(storage.merge_upsert_sample(
            Resolution::Minute,
            120,
            "sid-1",
            &SampleValue::Counter(5),
        ))
        .expect("merge");
        let due = block_on(storage.read_samples_before(Resolution::Minute, 180)).expect("due");
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].bucket_unix_s, 120);
        let windowed =
            block_on(storage.scan_samples(Resolution::Minute, 60, 180)).expect("windowed");
        assert_eq!(windowed.len(), 1);
        block_on(storage.delete_sample(Resolution::Minute, 120, "sid-1")).expect("delete");

        let calls = storage.calls.lock().expect("lock");
        assert!(calls.iter().any(|c| c == "batch_applied:b1"));
        assert!(calls.iter().any(|c| c == "record_batch:b1:3"));
        assert!(calls.iter().any(|c| c == "delete_sample:120:sid-1"));
    }
}
