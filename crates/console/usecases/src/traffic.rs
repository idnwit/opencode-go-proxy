//! Shared traffic-over-time assembly for the unified usage anatomy.
//!
//! `docs/specs/console/04-usage-views.md` unified anatomy rule 1: every usage
//! subject renders traffic stacked per model at the resolution the rolling
//! ladder of `../core/07-timeseries-metrics.md` selects. The ladder-union
//! read itself lives in `ladder_query.rs`; this module holds the per-model
//! merge grid, the columnar chart alignment, and the model-filter
//! projection shared by the member, token, and team screens.

use std::collections::BTreeMap;

use ocp_metrics_engine::{Aggregation, LabelMatcher};
use ocp_storage_contract::TimeSeriesStore;

use crate::ConsoleError;

/// Requests/tokens-over-time series aligned columnar for chart rendering.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TrafficSeries {
    /// Bucket start timestamps in unix seconds, ascending.
    pub timestamps: Vec<i64>,
    /// Model labels in ranked order (total desc, then name).
    pub labels: Vec<String>,
    /// Per-model values aligned to `timestamps` (`None` = no data bucket).
    pub series: Vec<Vec<Option<f64>>>,
    /// Bucket width in seconds of the queried resolution tier.
    pub bucket_secs: u64,
}

/// Per-model merged bucket grid: model -> bucket start unix s -> value.
pub(crate) type ModelBuckets = BTreeMap<String, BTreeMap<u64, f64>>;

/// Queries one counter metric across the ladder union and merges points onto
/// the span-resolution grid, keyed by the `model` label.
///
/// The union never double-counts because compaction prunes what it rolls up
/// and ratios are integer-aligned (`ladder_query.rs` module docs).
pub(crate) async fn merged_model_traffic<S>(
    storage: &S,
    metric: &str,
    matchers: Vec<LabelMatcher>,
    from_unix_s: u64,
    to_unix_s: u64,
) -> Result<(ModelBuckets, u64), ConsoleError>
where
    S: TimeSeriesStore,
{
    let streams = crate::ladder_query::union_range_query(
        storage,
        metric,
        matchers,
        from_unix_s,
        to_unix_s,
        &["model"],
        Aggregation::Sum,
    )
    .await?;
    let mut merged: ModelBuckets = BTreeMap::new();
    for stream in &streams {
        let model = stream.labels.get("model").unwrap_or("unknown").to_owned();
        let buckets = merged.entry(model).or_default();
        for point in &stream.points {
            *buckets.entry(point.timestamp_unix_s).or_insert(0.0) += point.value;
        }
    }
    let span = to_unix_s - from_unix_s;
    Ok((
        merged,
        crate::ladder_query::span_resolution(span).duration_secs(),
    ))
}

/// Builds columnar chart series and per-model totals from the merged grid.
pub(crate) fn align_traffic(
    merged: &ModelBuckets,
    bucket_secs: u64,
) -> (TrafficSeries, BTreeMap<String, u64>) {
    let mut model_totals: BTreeMap<String, u64> = BTreeMap::new();
    let mut ts_set = std::collections::BTreeSet::new();
    for (model, buckets) in merged {
        ts_set.extend(buckets.keys().copied());
        for value in buckets.values() {
            *model_totals.entry(model.clone()).or_insert(0) += *value as u64;
        }
    }
    let all_ts: Vec<u64> = ts_set.into_iter().collect();
    let mut ranked: Vec<String> = model_totals.keys().cloned().collect();
    ranked.sort_by_key(|model| {
        (
            std::cmp::Reverse(model_totals.get(model).copied().unwrap_or(0)),
            model.clone(),
        )
    });
    let timestamps: Vec<i64> = all_ts
        .iter()
        .map(|ts| i64::try_from(*ts).unwrap_or(0))
        .collect();
    let series = ranked
        .iter()
        .map(|model| {
            let buckets = merged.get(model);
            all_ts
                .iter()
                .map(|ts| buckets.and_then(|map| map.get(ts).copied()))
                .collect()
        })
        .collect();
    (
        TrafficSeries {
            timestamps,
            labels: ranked,
            series,
            bucket_secs,
        },
        model_totals,
    )
}

/// Applies the model filter to a traffic series in place, dropping every
/// non-matching label. The filter never applies to KPI rows
/// (`04-usage-views.md` unified anatomy rule 1).
pub(crate) fn filter_traffic(traffic: &mut TrafficSeries, filter: &str) {
    let keep: Vec<usize> = traffic
        .labels
        .iter()
        .enumerate()
        .filter(|(_, label)| *label == filter)
        .map(|(index, _)| index)
        .collect();
    traffic.series = keep
        .iter()
        .map(|index| traffic.series[*index].clone())
        .collect();
    traffic.labels = keep
        .iter()
        .map(|index| traffic.labels[*index].clone())
        .collect();
}
