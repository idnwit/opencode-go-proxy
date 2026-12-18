#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

pub mod bucket;
pub mod query;
pub mod types;

pub use bucket::{align_bucket_start, auto_resolution, estimate_quantile, merge_sample};
pub use query::{
    Aggregation, ColumnarTable, CompactionReport, DataPoint, IngestPoint, LabelMatcher, RangeQuery,
    TimeSeriesStream, to_columnar,
};
pub use types::{
    GaugeAggregate, HistogramValue, Label, LabelSet, MetricKind, MetricName, Resolution,
    RetentionPolicy, SampleValue, SeriesKey, TimeseriesError,
};
