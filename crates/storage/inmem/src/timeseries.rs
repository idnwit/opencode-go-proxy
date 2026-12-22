//! `TimeSeriesStore` implementation over in-memory sorted maps.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ocp_metrics_engine::{
    Aggregation, CompactionReport, DataPoint, IngestPoint, Label, LabelMatcher, LabelSet,
    RangeQuery, Resolution, SampleValue, SeriesKey, TimeSeriesStream, align_bucket_start,
    auto_resolution, estimate_quantile, merge_sample, plan_compaction,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};

use crate::{InMemoryStorage, state::State};

type SampleKey = (Resolution, u64, String);

pub(crate) struct StagedBatch {
    pub(crate) series: BTreeMap<String, SeriesKey>,
    pub(crate) samples: BTreeMap<SampleKey, SampleValue>,
}

struct CompactionOverlay {
    upserts: BTreeMap<SampleKey, SampleValue>,
    removals: BTreeSet<SampleKey>,
}

impl CompactionOverlay {
    fn new() -> Self {
        Self {
            upserts: BTreeMap::new(),
            removals: BTreeSet::new(),
        }
    }

    fn get<'a>(&'a self, state: &'a State, key: &SampleKey) -> Option<&'a SampleValue> {
        self.upserts.get(key).or_else(|| {
            (!self.removals.contains(key))
                .then(|| state.ts_samples.get(key))
                .flatten()
        })
    }

    fn collect_range(
        &self,
        state: &State,
        resolution: Resolution,
        cutoff: u64,
    ) -> BTreeMap<SampleKey, SampleValue> {
        let mut out = BTreeMap::new();
        if cutoff == 0 {
            return out;
        }
        let lower = (resolution, 0, String::new());
        let upper = (resolution, cutoff, String::new());
        for (key, value) in state.ts_samples.range(lower.clone()..upper.clone()) {
            if !self.removals.contains(key) {
                out.insert(key.clone(), value.clone());
            }
        }
        for (key, value) in self.upserts.range(lower..upper) {
            out.insert(key.clone(), value.clone());
        }
        out
    }

    fn apply(self, state: &mut State) {
        for key in self.removals {
            state.ts_samples.remove(&key);
        }
        for (key, value) in self.upserts {
            state.ts_samples.insert(key, value);
        }
    }
}

impl TimeSeriesStore for InMemoryStorage {
    async fn ingest_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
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
            Ok(true)
        })
    }

    async fn query_range(&self, query: &RangeQuery) -> Result<Vec<TimeSeriesStream>, StorageError> {
        validate_query(query)?;
        self.read(|state| {
            let resolution = query
                .resolution
                .unwrap_or_else(|| auto_resolution(query.to_unix_s - query.from_unix_s));

            let matching = matching_series(state, query)?;
            if matching.is_empty() {
                return Ok(Vec::new());
            }

            // Bucket start timestamps are matched directly against the half-open [from_unix_s, to_unix_s) window.
            let lower = (resolution, query.from_unix_s, String::new());
            let upper = (resolution, query.to_unix_s, String::new());
            let mut grouped: BTreeMap<&LabelSet, BTreeMap<u64, Vec<&SampleValue>>> =
                BTreeMap::new();
            for ((_, bucket_ts, canonical), sample) in state.ts_samples.range(lower..upper) {
                if let Some(projected) = matching.get(canonical.as_str()) {
                    grouped
                        .entry(projected)
                        .or_default()
                        .entry(*bucket_ts)
                        .or_default()
                        .push(sample);
                }
            }

            build_streams(grouped, query, resolution)
        })
    }

    async fn compact_and_prune(
        &self,
        now_unix_s: u64,
        batch_ttl_s: u64,
    ) -> Result<CompactionReport, StorageError> {
        self.write(|state| {
            let mut overlay = CompactionOverlay::new();
            let mut report = CompactionReport::default();

            for step in plan_compaction(now_unix_s) {
                let rolled = rollup_stage(
                    state,
                    &mut overlay,
                    step.source,
                    step.target,
                    step.cutoff_unix_s,
                )?;
                report.rolled_up = report.rolled_up.saturating_add(rolled);
                report.pruned_samples = report.pruned_samples.saturating_add(rolled);
            }

            overlay.apply(state);
            report.pruned_batches = prune_expired_batches(state, now_unix_s, batch_ttl_s);
            Ok(report)
        })
    }
}

pub(crate) fn stage_batch(
    state: &State,
    points: &[IngestPoint],
) -> Result<StagedBatch, StorageError> {
    let mut staged_series = BTreeMap::new();
    let mut staged_samples: BTreeMap<SampleKey, SampleValue> = BTreeMap::new();

    for pt in points {
        let canonical = pt.series.canonical_key();
        let bucket_ts = align_bucket_start(pt.timestamp_unix_s, Resolution::Minute);
        let key = (Resolution::Minute, bucket_ts, canonical.clone());

        let merged = match staged_samples
            .get(&key)
            .or_else(|| state.ts_samples.get(&key))
        {
            Some(existing) => {
                merge_sample(existing, &pt.value).map_err(|_| StorageError::InvalidInput)?
            }
            None => pt.value.clone(),
        };

        staged_samples.insert(key, merged);
        staged_series
            .entry(canonical)
            .or_insert_with(|| pt.series.clone());
    }

    Ok(StagedBatch {
        series: staged_series,
        samples: staged_samples,
    })
}

fn validate_query(query: &RangeQuery) -> Result<(), StorageError> {
    if query.from_unix_s >= query.to_unix_s {
        return Err(StorageError::InvalidInput);
    }
    if let Aggregation::Quantile(q) = query.aggregation
        && (!q.is_finite() || !(0.0..=1.0).contains(&q))
    {
        return Err(StorageError::InvalidInput);
    }
    Ok(())
}

fn matching_series<'a>(
    state: &'a State,
    query: &RangeQuery,
) -> Result<HashMap<&'a str, LabelSet>, StorageError> {
    let mut matching: HashMap<&str, LabelSet> = HashMap::new();
    for (canonical, series) in &state.ts_series {
        if matches_series(series, query) {
            let projected = project_labels(series.labels(), &query.group_by)?;
            matching.insert(canonical.as_str(), projected);
        }
    }
    Ok(matching)
}

fn build_streams(
    grouped: BTreeMap<&LabelSet, BTreeMap<u64, Vec<&SampleValue>>>,
    query: &RangeQuery,
    resolution: Resolution,
) -> Result<Vec<TimeSeriesStream>, StorageError> {
    let mut streams = Vec::new();
    for (labels, buckets) in grouped {
        if let Some(stream) = build_stream(labels, buckets, query, resolution)? {
            streams.push(stream);
        }
    }
    Ok(streams)
}

fn build_stream(
    labels: &LabelSet,
    buckets: BTreeMap<u64, Vec<&SampleValue>>,
    query: &RangeQuery,
    resolution: Resolution,
) -> Result<Option<TimeSeriesStream>, StorageError> {
    let mut points = Vec::with_capacity(buckets.len());
    for (timestamp_unix_s, samples) in buckets {
        if let Some(value) = reduce_bucket(&samples, query.aggregation, resolution)? {
            points.push(DataPoint {
                timestamp_unix_s,
                value,
            });
        }
    }
    if points.is_empty() {
        return Ok(None);
    }
    Ok(Some(TimeSeriesStream {
        metric: query.metric.clone(),
        labels: labels.clone(),
        points,
    }))
}

fn matches_series(series: &SeriesKey, query: &RangeQuery) -> bool {
    if series.metric() != &query.metric {
        return false;
    }
    query
        .matchers
        .iter()
        .all(|matcher| matches_matcher(series.labels(), matcher))
}

fn matches_matcher(labels: &LabelSet, matcher: &LabelMatcher) -> bool {
    match matcher {
        LabelMatcher::Eq(key, value) => labels.get(key) == Some(value.as_str()),
        LabelMatcher::In(key, values) => labels
            .get(key)
            .is_some_and(|actual| values.iter().any(|candidate| candidate == actual)),
    }
}

fn project_labels(labels: &LabelSet, group_by: &[String]) -> Result<LabelSet, StorageError> {
    if group_by.is_empty() {
        return Ok(labels.clone());
    }
    let mut projected = Vec::with_capacity(group_by.len());
    for key in group_by {
        if let Some(value) = labels.get(key) {
            let label = Label::new(key, value).map_err(|_| StorageError::InvalidInput)?;
            projected.push(label);
        }
    }
    LabelSet::new(projected).map_err(|_| StorageError::InvalidInput)
}

fn reduce_bucket(
    samples: &[&SampleValue],
    aggregation: Aggregation,
    resolution: Resolution,
) -> Result<Option<f64>, StorageError> {
    match aggregation {
        Aggregation::Sum => Ok(Some(
            samples
                .iter()
                .map(|sample| match sample {
                    SampleValue::Counter(v) => *v as f64,
                    SampleValue::Gauge(g) => g.sum,
                    SampleValue::Histogram(h) => h.count() as f64,
                })
                .sum(),
        )),
        Aggregation::Avg => Ok(reduce_avg(samples)),
        Aggregation::Min => Ok(reduce_extremum(samples, false)),
        Aggregation::Max => Ok(reduce_extremum(samples, true)),
        Aggregation::Rate => {
            let duration = resolution.duration_secs() as f64;
            let total: f64 = samples
                .iter()
                .map(|sample| match sample {
                    SampleValue::Counter(v) => *v as f64,
                    SampleValue::Gauge(g) => g.sum,
                    SampleValue::Histogram(h) => h.sum() as f64,
                })
                .sum();
            Ok(Some(total / duration))
        }
        Aggregation::Quantile(q) => reduce_quantile(samples, q),
    }
}

fn reduce_avg(samples: &[&SampleValue]) -> Option<f64> {
    let mut total_sum = 0.0_f64;
    let mut total_count = 0_u128;
    for sample in samples {
        match sample {
            SampleValue::Counter(v) => {
                total_sum += *v as f64;
                total_count += 1;
            }
            SampleValue::Gauge(g) => {
                total_sum += g.sum;
                total_count += u128::from(g.count);
            }
            SampleValue::Histogram(h) => {
                total_sum += h.sum() as f64;
                total_count += u128::from(h.count());
            }
        }
    }
    if total_count == 0 {
        None
    } else {
        Some(total_sum / (total_count as f64))
    }
}

fn extremum_candidate(sample: &SampleValue, is_max: bool) -> Option<f64> {
    match sample {
        SampleValue::Counter(v) => Some(*v as f64),
        SampleValue::Gauge(g) if g.count > 0 => Some(if is_max { g.max } else { g.min }),
        SampleValue::Gauge(_) => None,
        SampleValue::Histogram(h) if h.count() > 0 => Some(h.sum() as f64 / (h.count() as f64)),
        SampleValue::Histogram(_) => None,
    }
}

fn reduce_extremum(samples: &[&SampleValue], is_max: bool) -> Option<f64> {
    let pick = if is_max { f64::max } else { f64::min };
    samples
        .iter()
        .filter_map(|sample| extremum_candidate(sample, is_max))
        .reduce(pick)
}

fn reduce_quantile(samples: &[&SampleValue], q: f64) -> Result<Option<f64>, StorageError> {
    let mut merged: Option<SampleValue> = None;
    for sample in samples {
        if !matches!(sample, SampleValue::Histogram(_)) {
            return Err(StorageError::InvalidInput);
        }
        merged = Some(match merged {
            None => (*sample).clone(),
            Some(acc) => merge_sample(&acc, sample).map_err(|_| StorageError::InvalidInput)?,
        });
    }
    let Some(SampleValue::Histogram(hist)) = merged else {
        return Ok(None);
    };
    estimate_quantile(&hist, q).map_err(|_| StorageError::InvalidInput)
}

fn rollup_stage(
    state: &State,
    overlay: &mut CompactionOverlay,
    fine: Resolution,
    coarse: Resolution,
    effective_cutoff: u64,
) -> Result<u64, StorageError> {
    let candidates = overlay.collect_range(state, fine, effective_cutoff);
    let mut rolled = 0_u64;
    for (fine_key, sample) in candidates {
        let coarse_ts = align_bucket_start(fine_key.1, coarse);
        let coarse_key = (coarse, coarse_ts, fine_key.2.clone());
        let next = match overlay.get(state, &coarse_key) {
            Some(existing) => {
                merge_sample(existing, &sample).map_err(|_| StorageError::InvalidInput)?
            }
            None => sample,
        };
        overlay.upserts.insert(coarse_key, next);
        overlay.upserts.remove(&fine_key);
        overlay.removals.insert(fine_key);
        rolled = rolled.saturating_add(1);
    }
    Ok(rolled)
}

fn prune_expired_batches(state: &mut State, now_unix_s: u64, batch_ttl_s: u64) -> u64 {
    let batch_cutoff = now_unix_s.saturating_sub(batch_ttl_s);
    let mut pruned = 0_u64;
    state.ts_batches.retain(|_, ingested_at| {
        let expired = if batch_ttl_s > 0 {
            *ingested_at <= batch_cutoff
        } else {
            *ingested_at < batch_cutoff
        };
        if expired {
            pruned = pruned.saturating_add(1);
        }
        !expired
    });
    pruned
}
