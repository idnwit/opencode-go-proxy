use std::collections::{BTreeMap, BTreeSet};

use crate::resolution::Resolution;
use crate::types::{LabelSet, MetricName, SampleValue, SeriesKey, TimeseriesError};

/// Label filter matcher for `RangeQuery`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LabelMatcher {
    /// Exact match on label key/value.
    Eq(String, String),
    /// Matches any value in the provided list.
    In(String, Vec<String>),
}

/// Time-series reduction function across series or buckets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Aggregation {
    /// Sum values across matching series.
    Sum,
    /// Mean value across matching series.
    Avg,
    /// Minimum value.
    Min,
    /// Maximum value.
    Max,
    /// Per-second rate over bucket width.
    Rate,
    /// Interpolated quantile (`0.0..=1.0`) from histogram buckets.
    Quantile(f64),
}

/// Bounded range query over the time-series store.
#[derive(Clone, Debug, PartialEq)]
pub struct RangeQuery {
    pub metric: MetricName,
    pub matchers: Vec<LabelMatcher>,
    pub from_unix_s: u64,
    pub to_unix_s: u64,
    pub resolution: Option<Resolution>,
    pub group_by: Vec<String>,
    pub aggregation: Aggregation,
}

impl RangeQuery {
    /// Constructs and validates a `RangeQuery` (`from_unix_s < to_unix_s`).
    pub fn new(
        metric: MetricName,
        matchers: Vec<LabelMatcher>,
        from_unix_s: u64,
        to_unix_s: u64,
        resolution: Option<Resolution>,
        group_by: Vec<String>,
        aggregation: Aggregation,
    ) -> Result<Self, TimeseriesError> {
        let query = Self {
            metric,
            matchers,
            from_unix_s,
            to_unix_s,
            resolution,
            group_by,
            aggregation,
        };
        query.validate()?;
        Ok(query)
    }

    /// Checks the window and the quantile. The fields are public, so a store
    /// checks again before it plans the scan.
    pub(crate) fn validate(&self) -> Result<(), TimeseriesError> {
        if self.from_unix_s >= self.to_unix_s {
            return Err(TimeseriesError::InvalidRange);
        }
        if let Aggregation::Quantile(q) = self.aggregation
            && (!q.is_finite() || !(0.0..=1.0).contains(&q))
        {
            return Err(TimeseriesError::InvalidQuantile);
        }
        Ok(())
    }
}

/// Resolved query plan: the resolution to scan and the half-open bucket-start
/// window `[from_unix_s, to_unix_s)` matched against stored bucket starts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueryPlan {
    /// Resolution selected (explicit override or auto-selected from span).
    pub resolution: Resolution,
    /// Scan window start (inclusive) over bucket-start timestamps.
    pub from_unix_s: u64,
    /// Scan window end (exclusive) over bucket-start timestamps.
    pub to_unix_s: u64,
}

/// Plans a range query: resolves the resolution (explicit override or
/// auto-selected from the span per the query contract: `<= 15m -> 1m`,
/// `<= 1h -> 5m`, `<= 24h -> 30m`, `<= 30d -> 1h`, otherwise `1d`).
pub fn plan_range_query(query: &RangeQuery) -> QueryPlan {
    let resolution = query
        .resolution
        .unwrap_or_else(|| crate::resolution::auto_resolution(query.to_unix_s - query.from_unix_s));
    QueryPlan {
        resolution,
        from_unix_s: query.from_unix_s,
        to_unix_s: query.to_unix_s,
    }
}

/// Single numeric timestamped point inside a [`TimeSeriesStream`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DataPoint {
    pub timestamp_unix_s: u64,
    pub value: f64,
}

/// Ordered Prometheus-style series stream returned by range queries.
#[derive(Clone, Debug, PartialEq)]
pub struct TimeSeriesStream {
    pub metric: MetricName,
    pub labels: LabelSet,
    pub points: Vec<DataPoint>,
}

/// Raw ingested point emitted by a proxy node.
#[derive(Clone, Debug, PartialEq)]
pub struct IngestPoint {
    pub series: SeriesKey,
    pub timestamp_unix_s: u64,
    pub value: SampleValue,
}

/// Summary counters returned by `compact_and_prune`.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CompactionReport {
    pub rolled_up: u64,
    pub pruned_samples: u64,
    pub pruned_batches: u64,
}

/// Column-aligned `[timestamps, ...series]` view ready for `uPlot` JSON encoding.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnarTable {
    pub timestamps: Vec<u64>,
    pub series: Vec<Vec<Option<f64>>>,
}

/// Aligns arbitrary time-series streams onto sorted unique UTC timestamps.
pub fn to_columnar(streams: &[TimeSeriesStream]) -> ColumnarTable {
    let mut ts_set = BTreeSet::new();
    for stream in streams {
        for pt in &stream.points {
            ts_set.insert(pt.timestamp_unix_s);
        }
    }
    let timestamps: Vec<u64> = ts_set.into_iter().collect();
    let series = streams
        .iter()
        .map(|stream| {
            let map: BTreeMap<u64, f64> = stream
                .points
                .iter()
                .map(|pt| (pt.timestamp_unix_s, pt.value))
                .collect();
            timestamps.iter().map(|ts| map.get(ts).copied()).collect()
        })
        .collect();
    ColumnarTable { timestamps, series }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_range_query_selects_resolution_and_window() {
        let metric = MetricName::new("ocp_requests_total").expect("valid");

        // Explicit override wins over span-based auto-selection.
        let explicit = RangeQuery::new(
            metric.clone(),
            Vec::new(),
            0,
            60,
            Some(Resolution::Day),
            Vec::new(),
            Aggregation::Sum,
        )
        .expect("query");
        assert_eq!(
            plan_range_query(&explicit),
            QueryPlan {
                resolution: Resolution::Day,
                from_unix_s: 0,
                to_unix_s: 60,
            }
        );

        // Auto-selection follows the span ladder.
        let auto = RangeQuery::new(
            metric,
            Vec::new(),
            100,
            100 + 900,
            None,
            Vec::new(),
            Aggregation::Sum,
        )
        .expect("query");
        let plan = plan_range_query(&auto);
        assert_eq!(plan.resolution, Resolution::Minute);
        assert_eq!((plan.from_unix_s, plan.to_unix_s), (100, 1000));
    }

    #[test]
    fn validates_query_bounds_and_aligns_columnar_data() {
        let metric = MetricName::new("ocp_requests_total").expect("valid");
        assert_eq!(
            RangeQuery::new(
                metric.clone(),
                Vec::new(),
                200,
                200,
                None,
                Vec::new(),
                Aggregation::Sum
            ),
            Err(TimeseriesError::InvalidRange)
        );
        assert_eq!(
            RangeQuery::new(
                metric.clone(),
                Vec::new(),
                100,
                200,
                None,
                Vec::new(),
                Aggregation::Quantile(1.2)
            ),
            Err(TimeseriesError::InvalidQuantile)
        );

        let s1 = TimeSeriesStream {
            metric: metric.clone(),
            labels: LabelSet::empty(),
            points: vec![
                DataPoint {
                    timestamp_unix_s: 60,
                    value: 10.0,
                },
                DataPoint {
                    timestamp_unix_s: 180,
                    value: 30.0,
                },
            ],
        };
        let s2 = TimeSeriesStream {
            metric,
            labels: LabelSet::empty(),
            points: vec![DataPoint {
                timestamp_unix_s: 120,
                value: 20.0,
            }],
        };

        let table = to_columnar(&[s1, s2]);
        assert_eq!(table.timestamps, vec![60, 120, 180]);
        assert_eq!(
            table.series,
            vec![
                vec![Some(10.0), None, Some(30.0)],
                vec![None, Some(20.0), None],
            ]
        );
    }
}
