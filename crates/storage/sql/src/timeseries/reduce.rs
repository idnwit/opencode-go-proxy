//! Pure bucket reduction and stream projection.

use std::collections::{BTreeMap, HashMap};

use ocp_metrics_engine::{
    Aggregation, DataPoint, Label, LabelMatcher, LabelSet, MetricKind, MetricName, RangeQuery,
    Resolution, SampleValue, TimeSeriesStream, estimate_quantile, merge_sample,
};
use ocp_storage_contract::StorageError;

use super::codec::decode_labels;
use crate::models::TsSeriesRow;

fn matches_one(labels: &LabelSet, matcher: &LabelMatcher) -> bool {
    match matcher {
        LabelMatcher::Eq(key, expected) => labels.get(key) == Some(expected.as_str()),
        LabelMatcher::In(key, allowed) => labels
            .get(key)
            .is_some_and(|actual| allowed.iter().any(|candidate| candidate == actual)),
    }
}

fn matches_all(labels: &LabelSet, matchers: &[LabelMatcher]) -> bool {
    matchers.iter().all(|matcher| matches_one(labels, matcher))
}

fn project_labels(labels: &LabelSet, group_by: &[String]) -> LabelSet {
    if group_by.is_empty() {
        return LabelSet::empty();
    }
    let projected: Vec<Label> = labels
        .iter()
        .filter(|label| group_by.iter().any(|key| key == label.key()))
        .cloned()
        .collect();
    LabelSet::new(projected).expect("subset of valid LabelSet stays within bounds")
}

fn reduce_bucket(
    samples: &[SampleValue],
    resolution: Resolution,
    aggregation: Aggregation,
) -> Result<Option<f64>, StorageError> {
    let Some(first) = samples.first() else {
        return Ok(None);
    };
    let kind = first.kind();
    if samples.iter().any(|sample| sample.kind() != kind) {
        return Err(StorageError::InvalidInput);
    }
    match kind {
        MetricKind::Counter => reduce_counters(samples, resolution, aggregation),
        MetricKind::Gauge => reduce_gauges(samples, resolution, aggregation),
        MetricKind::Histogram => reduce_histograms(samples, resolution, aggregation),
    }
}

fn reduce_counters(
    samples: &[SampleValue],
    resolution: Resolution,
    aggregation: Aggregation,
) -> Result<Option<f64>, StorageError> {
    let mut sum: u128 = 0;
    let mut min = u64::MAX;
    let mut max = 0_u64;
    for sample in samples {
        let SampleValue::Counter(value) = sample else {
            return Err(StorageError::InvalidInput);
        };
        sum = sum.saturating_add(u128::from(*value));
        min = min.min(*value);
        max = max.max(*value);
    }
    match aggregation {
        Aggregation::Sum => Ok(Some(sum as f64)),
        Aggregation::Avg => Ok(Some((sum as f64) / (samples.len() as f64))),
        Aggregation::Min => Ok(Some(min as f64)),
        Aggregation::Max => Ok(Some(max as f64)),
        Aggregation::Rate => Ok(Some((sum as f64) / (resolution.duration_secs() as f64))),
        Aggregation::Quantile(_) => Err(StorageError::InvalidInput),
    }
}

fn reduce_gauges(
    samples: &[SampleValue],
    resolution: Resolution,
    aggregation: Aggregation,
) -> Result<Option<f64>, StorageError> {
    let mut total_count: u128 = 0;
    let mut total_sum = 0.0_f64;
    let mut total_last = 0.0_f64;
    let mut min_val = f64::INFINITY;
    let mut max_val = f64::NEG_INFINITY;
    for sample in samples {
        let SampleValue::Gauge(gauge) = sample else {
            return Err(StorageError::InvalidInput);
        };
        total_count = total_count.saturating_add(u128::from(gauge.count));
        total_sum += gauge.sum;
        total_last += gauge.last;
        min_val = min_val.min(gauge.min);
        max_val = max_val.max(gauge.max);
    }
    match aggregation {
        Aggregation::Sum => Ok(Some(total_last)),
        Aggregation::Avg => {
            if total_count == 0 {
                Ok(None)
            } else {
                Ok(Some(total_sum / (total_count as f64)))
            }
        }
        Aggregation::Min => Ok(Some(min_val)),
        Aggregation::Max => Ok(Some(max_val)),
        Aggregation::Rate => Ok(Some(total_last / (resolution.duration_secs() as f64))),
        Aggregation::Quantile(_) => Err(StorageError::InvalidInput),
    }
}

fn reduce_histogram_quantile(samples: &[SampleValue], q: f64) -> Result<Option<f64>, StorageError> {
    let mut merged = samples[0].clone();
    for sample in &samples[1..] {
        merged = merge_sample(&merged, sample).map_err(|_| StorageError::InvalidInput)?;
    }
    let SampleValue::Histogram(hist) = merged else {
        return Err(StorageError::InvalidInput);
    };
    estimate_quantile(&hist, q).map_err(|_| StorageError::InvalidInput)
}

#[derive(Default)]
struct HistogramTotals {
    sum: u128,
    count: u128,
    min_sum: u64,
    max_sum: u64,
}

fn sum_histograms(samples: &[SampleValue]) -> Result<HistogramTotals, StorageError> {
    let mut totals = HistogramTotals {
        min_sum: u64::MAX,
        ..HistogramTotals::default()
    };
    for sample in samples {
        let SampleValue::Histogram(hist) = sample else {
            return Err(StorageError::InvalidInput);
        };
        totals.sum = totals.sum.saturating_add(u128::from(hist.sum()));
        totals.count = totals.count.saturating_add(u128::from(hist.count()));
        totals.min_sum = totals.min_sum.min(hist.sum());
        totals.max_sum = totals.max_sum.max(hist.sum());
    }
    Ok(totals)
}

fn reduce_histograms(
    samples: &[SampleValue],
    resolution: Resolution,
    aggregation: Aggregation,
) -> Result<Option<f64>, StorageError> {
    if let Aggregation::Quantile(q) = aggregation {
        return reduce_histogram_quantile(samples, q);
    }
    let totals = sum_histograms(samples)?;
    match aggregation {
        Aggregation::Sum => Ok(Some(totals.sum as f64)),
        Aggregation::Avg => {
            if totals.count == 0 {
                Ok(None)
            } else {
                Ok(Some((totals.sum as f64) / (totals.count as f64)))
            }
        }
        Aggregation::Min => Ok(Some(totals.min_sum as f64)),
        Aggregation::Max => Ok(Some(totals.max_sum as f64)),
        Aggregation::Rate => Ok(Some(
            (totals.count as f64) / (resolution.duration_secs() as f64),
        )),
        Aggregation::Quantile(_) => unreachable!("handled above"),
    }
}

pub(super) fn validate_range_query(query: &RangeQuery) -> Result<(), StorageError> {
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

pub(super) fn match_series_rows(
    series_rows: Vec<TsSeriesRow>,
    query: &RangeQuery,
) -> Result<HashMap<String, LabelSet>, StorageError> {
    let mut matched_series: HashMap<String, LabelSet> = HashMap::new();
    for row in series_rows {
        MetricName::new(&row.metric).map_err(|_| StorageError::Unavailable)?;
        let labels = decode_labels(&row.labels_encoded)?;
        if matches_all(&labels, &query.matchers) {
            let projected = project_labels(&labels, &query.group_by);
            matched_series.insert(row.series_id, projected);
        }
    }
    Ok(matched_series)
}

pub(super) fn build_streams(
    grouped: BTreeMap<LabelSet, BTreeMap<u64, Vec<SampleValue>>>,
    query: &RangeQuery,
    resolution: Resolution,
) -> Result<Vec<TimeSeriesStream>, StorageError> {
    let mut streams = Vec::with_capacity(grouped.len());
    for (labels, buckets) in grouped {
        if let Some(stream) = build_stream(labels, buckets, query, resolution)? {
            streams.push(stream);
        }
    }
    Ok(streams)
}

fn build_stream(
    labels: LabelSet,
    buckets: BTreeMap<u64, Vec<SampleValue>>,
    query: &RangeQuery,
    resolution: Resolution,
) -> Result<Option<TimeSeriesStream>, StorageError> {
    let mut points = Vec::with_capacity(buckets.len());
    for (bucket_ts, samples) in buckets {
        if let Some(value) = reduce_bucket(&samples, resolution, query.aggregation)? {
            points.push(DataPoint {
                timestamp_unix_s: bucket_ts,
                value,
            });
        }
    }
    if points.is_empty() {
        return Ok(None);
    }
    Ok(Some(TimeSeriesStream {
        metric: query.metric.clone(),
        labels,
        points,
    }))
}
