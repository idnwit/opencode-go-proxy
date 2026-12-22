#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

pub mod compaction;
pub mod merge;
pub mod query;
pub mod reduce;
pub mod resolution;
pub mod storage;
pub mod types;

pub use compaction::{CompactionStep, plan_compaction};
pub use merge::{estimate_quantile, merge_sample};
pub use query::{
    Aggregation, ColumnarTable, CompactionReport, DataPoint, IngestPoint, LabelMatcher, QueryPlan,
    RangeQuery, TimeSeriesStream, plan_range_query, to_columnar,
};
pub use reduce::RangeFold;
pub use resolution::{
    Resolution, align_bucket_start, auto_resolution, bucket_due, bucket_end_unix_s,
    retention_cutoff,
};
pub use storage::{MetricsStorage, StoredSample, StoredSeries, fold_ingest_points};
pub use types::{
    GaugeAggregate, HistogramValue, Label, LabelSet, MetricName, SampleValue, SeriesKey,
    TimeseriesError,
};
