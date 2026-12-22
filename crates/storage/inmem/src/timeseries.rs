//! `TimeSeriesStore` implementation over in-memory sorted maps.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ocp_metrics_engine::{
    CompactionReport, IngestPoint, LabelSet, RangeFold, RangeQuery, Resolution, SampleValue,
    SeriesKey, TimeSeriesStream, align_bucket_start, fold_ingest_points, merge_sample,
    plan_compaction,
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
        let mut fold = RangeFold::new(query).map_err(|_| StorageError::InvalidInput)?;
        self.read(|state| {
            let matching: HashMap<&str, LabelSet> = state
                .ts_series
                .iter()
                .filter(|(_, series)| series.metric() == &query.metric)
                .filter_map(|(canonical, series)| {
                    Some((canonical.as_str(), fold.project(series.labels())?))
                })
                .collect();

            let plan = fold.plan();
            let lower = (plan.resolution, plan.from_unix_s, String::new());
            let upper = (plan.resolution, plan.to_unix_s, String::new());
            for ((_, bucket_ts, canonical), sample) in state.ts_samples.range(lower..upper) {
                if let Some(labels) = matching.get(canonical.as_str()) {
                    fold.add(labels, *bucket_ts, sample.clone());
                }
            }

            fold.finish().map_err(|_| StorageError::InvalidInput)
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
    let mut staged = StagedBatch {
        series: BTreeMap::new(),
        samples: BTreeMap::new(),
    };
    for (series, bucket_ts, value) in
        fold_ingest_points(points).map_err(|_| StorageError::InvalidInput)?
    {
        let canonical = series.canonical_key();
        let key = (Resolution::Minute, bucket_ts, canonical.clone());
        let merged = match state.ts_samples.get(&key) {
            Some(existing) => {
                merge_sample(existing, &value).map_err(|_| StorageError::InvalidInput)?
            }
            None => value,
        };
        staged.samples.insert(key, merged);
        staged.series.entry(canonical).or_insert(series);
    }
    Ok(staged)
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
