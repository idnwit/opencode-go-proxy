//! Pure range-query reduction shared by every storage adapter.
//!
//! Adapters only select stored samples; series matching, label projection, and
//! bucket reduction live here, so every backend answers a [`RangeQuery`]
//! identically.

use std::collections::BTreeMap;

use crate::merge::{estimate_quantile, merge_sample};
use crate::query::{
    Aggregation, DataPoint, LabelMatcher, QueryPlan, RangeQuery, TimeSeriesStream, plan_range_query,
};
use crate::resolution::Resolution;
use crate::types::{Label, LabelSet, MetricKind, SampleValue, TimeseriesError};

/// Folds the selected samples of one range query into ordered streams.
pub struct RangeFold<'q> {
    query: &'q RangeQuery,
    plan: QueryPlan,
    grouped: BTreeMap<LabelSet, BTreeMap<u64, Vec<SampleValue>>>,
}

impl<'q> RangeFold<'q> {
    /// Validates the query and resolves its scan plan.
    pub fn new(query: &'q RangeQuery) -> Result<Self, TimeseriesError> {
        query.validate()?;
        Ok(Self {
            query,
            plan: plan_range_query(query),
            grouped: BTreeMap::new(),
        })
    }

    /// Returns the resolution and bucket window to scan.
    pub fn plan(&self) -> QueryPlan {
        self.plan
    }

    /// Returns the output labels of one stored series of the queried metric, or
    /// `None` when a matcher excludes it.
    ///
    /// Only `group_by` labels survive, so an empty `group_by` collapses every
    /// matching series into one unlabelled stream.
    pub fn project(&self, labels: &LabelSet) -> Option<LabelSet> {
        let matches = self
            .query
            .matchers
            .iter()
            .all(|matcher| matches_one(labels, matcher));
        matches.then(|| project_labels(labels, &self.query.group_by))
    }

    /// Adds one stored sample under the labels [`Self::project`] returned.
    ///
    /// Add samples in a stable series order: floating-point gauge sums depend
    /// on it.
    pub fn add(&mut self, projected: &LabelSet, bucket_unix_s: u64, sample: SampleValue) {
        if !self.grouped.contains_key(projected) {
            self.grouped.insert(projected.clone(), BTreeMap::new());
        }
        if let Some(buckets) = self.grouped.get_mut(projected) {
            buckets.entry(bucket_unix_s).or_default().push(sample);
        }
    }

    /// Reduces every bucket and returns the non-empty streams in label order.
    pub fn finish(self) -> Result<Vec<TimeSeriesStream>, TimeseriesError> {
        let mut streams = Vec::with_capacity(self.grouped.len());
        for (labels, buckets) in self.grouped {
            let mut points = Vec::with_capacity(buckets.len());
            for (timestamp_unix_s, samples) in buckets {
                let reduced =
                    reduce_bucket(&samples, self.plan.resolution, self.query.aggregation)?;
                if let Some(value) = reduced {
                    points.push(DataPoint {
                        timestamp_unix_s,
                        value,
                    });
                }
            }
            if !points.is_empty() {
                streams.push(TimeSeriesStream {
                    metric: self.query.metric.clone(),
                    labels,
                    points,
                });
            }
        }
        Ok(streams)
    }
}

fn matches_one(labels: &LabelSet, matcher: &LabelMatcher) -> bool {
    match matcher {
        LabelMatcher::Eq(key, expected) => labels.get(key) == Some(expected.as_str()),
        LabelMatcher::In(key, allowed) => labels
            .get(key)
            .is_some_and(|actual| allowed.iter().any(|candidate| candidate == actual)),
    }
}

fn project_labels(labels: &LabelSet, group_by: &[String]) -> LabelSet {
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
) -> Result<Option<f64>, TimeseriesError> {
    let Some(first) = samples.first() else {
        return Ok(None);
    };
    match first.kind() {
        MetricKind::Counter => reduce_counters(samples, resolution, aggregation).map(Some),
        MetricKind::Gauge => reduce_gauges(samples, resolution, aggregation),
        MetricKind::Histogram => reduce_histograms(samples, resolution, aggregation),
    }
}

fn reduce_counters(
    samples: &[SampleValue],
    resolution: Resolution,
    aggregation: Aggregation,
) -> Result<f64, TimeseriesError> {
    let mut sum: u128 = 0;
    let mut min = u64::MAX;
    let mut max = 0_u64;
    for sample in samples {
        let SampleValue::Counter(value) = sample else {
            return Err(TimeseriesError::IncompatibleMerge);
        };
        sum = sum.saturating_add(u128::from(*value));
        min = min.min(*value);
        max = max.max(*value);
    }
    match aggregation {
        Aggregation::Sum => Ok(sum as f64),
        Aggregation::Avg => Ok((sum as f64) / (samples.len() as f64)),
        Aggregation::Min => Ok(min as f64),
        Aggregation::Max => Ok(max as f64),
        Aggregation::Rate => Ok((sum as f64) / (resolution.duration_secs() as f64)),
        Aggregation::Quantile(_) => Err(TimeseriesError::IncompatibleMerge),
    }
}

/// A gauge is a level, so summing series adds their latest levels rather than
/// every observation inside the bucket.
fn reduce_gauges(
    samples: &[SampleValue],
    resolution: Resolution,
    aggregation: Aggregation,
) -> Result<Option<f64>, TimeseriesError> {
    let mut count: u128 = 0;
    let mut sum = 0.0_f64;
    let mut last = 0.0_f64;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for sample in samples {
        let SampleValue::Gauge(gauge) = sample else {
            return Err(TimeseriesError::IncompatibleMerge);
        };
        count = count.saturating_add(u128::from(gauge.count));
        sum += gauge.sum;
        last += gauge.last;
        min = min.min(gauge.min);
        max = max.max(gauge.max);
    }
    match aggregation {
        Aggregation::Sum => Ok(Some(last)),
        Aggregation::Avg => Ok((count > 0).then(|| sum / (count as f64))),
        Aggregation::Min => Ok(Some(min)),
        Aggregation::Max => Ok(Some(max)),
        Aggregation::Rate => Ok(Some(last / (resolution.duration_secs() as f64))),
        Aggregation::Quantile(_) => Err(TimeseriesError::IncompatibleMerge),
    }
}

/// `Sum`, `Min`, and `Max` read each series' observed total, `Avg` is the mean
/// observation, and `Rate` counts observations per second.
fn reduce_histograms(
    samples: &[SampleValue],
    resolution: Resolution,
    aggregation: Aggregation,
) -> Result<Option<f64>, TimeseriesError> {
    if let Aggregation::Quantile(q) = aggregation {
        return reduce_quantile(samples, q);
    }
    let mut sum: u128 = 0;
    let mut count: u128 = 0;
    let mut min = u64::MAX;
    let mut max = 0_u64;
    for sample in samples {
        let SampleValue::Histogram(hist) = sample else {
            return Err(TimeseriesError::IncompatibleMerge);
        };
        sum = sum.saturating_add(u128::from(hist.sum()));
        count = count.saturating_add(u128::from(hist.count()));
        min = min.min(hist.sum());
        max = max.max(hist.sum());
    }
    Ok(match aggregation {
        Aggregation::Sum => Some(sum as f64),
        Aggregation::Avg => (count > 0).then(|| (sum as f64) / (count as f64)),
        Aggregation::Min => Some(min as f64),
        Aggregation::Max => Some(max as f64),
        Aggregation::Rate => Some((count as f64) / (resolution.duration_secs() as f64)),
        Aggregation::Quantile(_) => None,
    })
}

fn reduce_quantile(samples: &[SampleValue], q: f64) -> Result<Option<f64>, TimeseriesError> {
    let Some((first, rest)) = samples.split_first() else {
        return Ok(None);
    };
    let mut merged = first.clone();
    for sample in rest {
        merged = merge_sample(&merged, sample)?;
    }
    let SampleValue::Histogram(hist) = merged else {
        return Err(TimeseriesError::IncompatibleMerge);
    };
    estimate_quantile(&hist, q)
}

#[cfg(test)]
mod tests;
