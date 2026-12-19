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
}
