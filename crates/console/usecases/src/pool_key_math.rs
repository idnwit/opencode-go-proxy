//! Ops-metric query and normalization helpers for the pool-key usage
//! detail: metric specs over the shared ladder-union query
//! (`crate::ladder_query`), stream alignment, and the pure derivation math
//! (`ratio`/`median`/`share`).
//!
//! Split from `pool_key_usage.rs` for the file-size budget.

use std::collections::BTreeMap;

use ocp_metrics_engine::{Aggregation, LabelMatcher, TimeSeriesStream};
use ocp_storage_contract::TimeSeriesStore;

use crate::ConsoleError;
use crate::pool_key_usage::SeriesChart;

/// Ratio of two counters derived at query time; `None` for zero denominators
/// (`04-usage-views.md` rule 2 — ratios are never stored series).
pub(crate) fn ratio(numerator: f64, denominator: f64) -> Option<f64> {
    if denominator > 0.0 {
        Some(numerator / denominator)
    } else {
        None
    }
}

/// Median of a set of per-key rates; `None` for an empty set.
pub(crate) fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some((sorted[mid - 1] + sorted[mid]) / 2.0)
    }
}

/// Integer percent share of a total; `None` for a zero total.
pub(crate) fn share_percent(part: f64, total: f64) -> Option<u8> {
    if total <= 0.0 {
        return None;
    }
    let pct = (part * 100.0 / total).round();
    Some(u8::try_from(pct.min(100.0) as u64).unwrap_or(100))
}

/// Sums every point of every stream.
pub(crate) fn sum_streams(streams: &[TimeSeriesStream]) -> f64 {
    streams
        .iter()
        .flat_map(|stream| stream.points.iter())
        .map(|point| point.value)
        .sum()
}

/// Aligns streams into one chart keyed by `label_key`'s projected value.
///
/// Streams missing the label fall under `unknown`. Series are ordered by
/// descending total so the chart legend ranks contributors; ties break
/// alphabetically for determinism.
pub(crate) fn align_streams(streams: &[TimeSeriesStream], label_key: &str) -> SeriesChart {
    let mut timestamps: Vec<u64> = streams
        .iter()
        .flat_map(|stream| stream.points.iter().map(|point| point.timestamp_unix_s))
        .collect();
    timestamps.sort_unstable();
    timestamps.dedup();
    let mut by_name: BTreeMap<String, BTreeMap<u64, f64>> = BTreeMap::new();
    for stream in streams {
        let name = stream.labels.get(label_key).unwrap_or("unknown").to_owned();
        let entry = by_name.entry(name).or_default();
        for point in &stream.points {
            *entry.entry(point.timestamp_unix_s).or_insert(0.0) += point.value;
        }
    }
    let mut series: Vec<(String, Vec<Option<f64>>, f64)> = by_name
        .into_iter()
        .map(|(name, points)| {
            let total: f64 = points.values().sum();
            let values: Vec<Option<f64>> = timestamps
                .iter()
                .map(|ts| points.get(ts).copied())
                .collect();
            (name, values, total)
        })
        .collect();
    series.sort_by(|a, b| b.2.total_cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    SeriesChart {
        timestamps_unix: timestamps,
        series: series
            .into_iter()
            .map(|(name, values, _)| (name, values))
            .collect(),
    }
}

/// Aligns explicitly named optional streams into one chart, skipping absent
/// streams and streams without points. Series keep the given order.
pub(crate) fn align_named(named: &[(&str, Option<&TimeSeriesStream>)]) -> SeriesChart {
    let present: Vec<(&str, &TimeSeriesStream)> = named
        .iter()
        .filter_map(|(name, stream)| stream.map(|stream| (*name, stream)))
        .collect();
    let mut timestamps: Vec<u64> = present
        .iter()
        .flat_map(|(_, stream)| stream.points.iter().map(|point| point.timestamp_unix_s))
        .collect();
    timestamps.sort_unstable();
    timestamps.dedup();
    let series = present
        .into_iter()
        .map(|(name, stream)| {
            let points: BTreeMap<u64, f64> = stream
                .points
                .iter()
                .map(|point| (point.timestamp_unix_s, point.value))
                .collect();
            let values = timestamps
                .iter()
                .map(|ts| points.get(ts).copied())
                .collect();
            (name.to_owned(), values)
        })
        .collect();
    SeriesChart {
        timestamps_unix: timestamps,
        series,
    }
}

pub(crate) fn stream_total(stream: &TimeSeriesStream) -> f64 {
    stream.points.iter().map(|point| point.value).sum()
}

pub(crate) fn eq_matcher(key: &str, value: &str) -> LabelMatcher {
    LabelMatcher::Eq(key.to_owned(), value.to_owned())
}

/// One metric query specification: metric, label matchers, projection, and
/// reduction. Bundled so query construction stays under the argument budget.
#[derive(Clone)]
pub(crate) struct MetricSpec {
    metric: &'static str,
    matchers: Vec<LabelMatcher>,
    group_by: Vec<String>,
    aggregation: Aggregation,
}

impl MetricSpec {
    pub(crate) fn new(
        metric: &'static str,
        matchers: Vec<LabelMatcher>,
        group_by: &[&str],
        aggregation: Aggregation,
    ) -> Self {
        Self {
            metric,
            matchers,
            group_by: group_by.iter().map(|key| (*key).to_owned()).collect(),
            aggregation,
        }
    }
}

/// Runs one metric query as a resolution-ladder union, mapping validation
/// and backend failures.
///
/// Additivity is derived from the spec's aggregation: counter `Sum`/`Rate`
/// reductions regrid onto the span-resolution grid by exact summation;
/// quantile and gauge reductions concatenate truthful per-bucket points at
/// native timestamps (`ladder_query.rs` module docs). The `Sum` regrid
/// applies to the pool-key screen's counters; its ttft quantiles and quota
/// gauges take the native-timestamp path.
pub(crate) async fn query<T: TimeSeriesStore>(
    ts: &T,
    spec: &MetricSpec,
    from_unix_s: u64,
    to_unix_s: u64,
) -> Result<Vec<TimeSeriesStream>, ConsoleError> {
    crate::ladder_query::union_range_query(
        ts,
        spec.metric,
        spec.matchers.clone(),
        from_unix_s,
        to_unix_s,
        &spec.group_by.iter().map(String::as_str).collect::<Vec<_>>(),
        spec.aggregation,
    )
    .await
}
