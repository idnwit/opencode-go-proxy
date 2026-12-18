use std::fmt;

const MAX_METRIC_LEN: usize = 128;
const MAX_LABELS: usize = 12;
const MAX_LABEL_KEY_LEN: usize = 64;
const MAX_LABEL_VALUE_LEN: usize = 128;

/// Validation and merge failures for time-series values and queries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TimeseriesError {
    /// Metric name failed `[a-z_:][a-z0-9_:]*` or length bounds.
    InvalidMetricName,
    /// Label key or value failed length or character constraints.
    InvalidLabel,
    /// Label set exceeded maximum allowed label count.
    TooManyLabels,
    /// Histogram bucket boundaries or counts shape was invalid.
    InvalidHistogram,
    /// Samples have incompatible kinds or histogram boundaries.
    IncompatibleMerge,
    /// Time range is empty or inverted (`from_unix_s >= to_unix_s`).
    InvalidRange,
    /// Quantile parameter is outside `[0.0, 1.0]` or non-finite.
    InvalidQuantile,
}

impl fmt::Display for TimeseriesError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            Self::InvalidMetricName => "invalid metric name",
            Self::InvalidLabel => "invalid label key or value",
            Self::TooManyLabels => "too many labels on series",
            Self::InvalidHistogram => "invalid histogram bounds or bucket counts",
            Self::IncompatibleMerge => "incompatible sample types or histogram bounds",
            Self::InvalidRange => "invalid query time range",
            Self::InvalidQuantile => "invalid quantile parameter",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for TimeseriesError {}

/// Validated Prometheus-style ASCII metric name matching `[a-z_:][a-z0-9_:]*`.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct MetricName(String);

impl MetricName {
    /// Validates and constructs a metric name.
    pub fn new(raw: impl AsRef<str>) -> Result<Self, TimeseriesError> {
        let s = raw.as_ref();
        let bytes = s.as_bytes();
        if bytes.is_empty() || bytes.len() > MAX_METRIC_LEN {
            return Err(TimeseriesError::InvalidMetricName);
        }
        let first = bytes[0];
        if !(first.is_ascii_lowercase() || first == b'_' || first == b':') {
            return Err(TimeseriesError::InvalidMetricName);
        }
        if !bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b':')
        {
            return Err(TimeseriesError::InvalidMetricName);
        }
        Ok(Self(s.to_owned()))
    }

    /// Returns the raw metric name string.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A single validated series label pair.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct Label {
    key: String,
    value: String,
}

impl Label {
    /// Validates and constructs a label pair.
    pub fn new(key: impl AsRef<str>, value: impl AsRef<str>) -> Result<Self, TimeseriesError> {
        let k = key.as_ref();
        let v = value.as_ref();
        if k.is_empty()
            || k.len() > MAX_LABEL_KEY_LEN
            || k.chars().any(|c| c.is_control() || c.is_whitespace())
            || v.len() > MAX_LABEL_VALUE_LEN
            || v.chars().any(char::is_control)
        {
            return Err(TimeseriesError::InvalidLabel);
        }
        Ok(Self {
            key: k.to_owned(),
            value: v.to_owned(),
        })
    }

    /// Label key.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Label value.
    pub fn value(&self) -> &str {
        &self.value
    }
}

/// Canonically sorted, bounded label set (`<= 12` labels).
#[derive(Clone, Debug, Default, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LabelSet(Vec<Label>);

impl LabelSet {
    /// Returns an empty label set.
    pub fn empty() -> Self {
        Self(Vec::new())
    }

    /// Sorts labels by key, deduplicates keys (last wins after stable sort by key), and enforces bounds.
    pub fn new(mut labels: Vec<Label>) -> Result<Self, TimeseriesError> {
        labels.sort_by(|a, b| a.key.cmp(&b.key));
        labels.dedup_by(|later, earlier| {
            if later.key == earlier.key {
                earlier.value = std::mem::take(&mut later.value);
                true
            } else {
                false
            }
        });
        if labels.len() > MAX_LABELS {
            return Err(TimeseriesError::TooManyLabels);
        }
        Ok(Self(labels))
    }

    /// Iterates over sorted labels.
    pub fn iter(&self) -> impl Iterator<Item = &Label> {
        self.0.iter()
    }

    /// Number of labels in the set.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the label set is empty.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Looks up a label value by key.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .binary_search_by(|label| label.key.as_str().cmp(key))
            .ok()
            .map(|idx| self.0[idx].value.as_str())
    }
}

/// Unique series identifier pairing metric name and canonical labels.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SeriesKey {
    metric: MetricName,
    labels: LabelSet,
}

impl SeriesKey {
    /// Creates a new series key.
    pub fn new(metric: MetricName, labels: LabelSet) -> Self {
        Self { metric, labels }
    }

    /// Metric name.
    pub fn metric(&self) -> &MetricName {
        &self.metric
    }

    /// Canonical label set.
    pub fn labels(&self) -> &LabelSet {
        &self.labels
    }

    /// Formats canonical Prometheus stream notation (`metric{k1="v1",...}`).
    pub fn canonical_key(&self) -> String {
        if self.labels.is_empty() {
            return self.metric.as_str().to_owned();
        }
        let mut out = String::from(self.metric.as_str());
        out.push('{');
        for (idx, label) in self.labels.iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(label.key());
            out.push_str("=\"");
            for ch in label.value().chars() {
                match ch {
                    '\\' => out.push_str("\\\\"),
                    '"' => out.push_str("\\\""),
                    _ => out.push(ch),
                }
            }
            out.push('"');
        }
        out.push('}');
        out
    }
}

/// Closed set of Prometheus-style metric kinds.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MetricKind {
    /// Monotonic saturating integer counter.
    Counter,
    /// Point-in-time gauge summarized across a bucket.
    Gauge,
    /// Latency/distribution histogram with fixed ascending boundaries plus `+Inf`.
    Histogram,
}

/// Summarized gauge statistics inside a bucket.
#[derive(Clone, Debug, PartialEq)]
pub struct GaugeAggregate {
    pub count: u64,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
    pub last: f64,
    pub last_ts_unix_s: u64,
}

impl GaugeAggregate {
    /// Builds a single-observation gauge aggregate.
    pub fn single(value: f64, ts_unix_s: u64) -> Self {
        Self {
            count: 1,
            sum: value,
            min: value,
            max: value,
            last: value,
            last_ts_unix_s: ts_unix_s,
        }
    }
}

/// Cumulative latency histogram bucket counts (`counts.len() == bounds_ms.len() + 1`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HistogramValue {
    bounds_ms: Vec<u64>,
    counts: Vec<u64>,
    sum: u64,
    count: u64,
}

impl HistogramValue {
    /// Validates strictly ascending boundaries and matching `counts` vector (`+Inf` tail included).
    pub fn new(
        bounds_ms: Vec<u64>,
        counts: Vec<u64>,
        sum: u64,
        count: u64,
    ) -> Result<Self, TimeseriesError> {
        if counts.len() != bounds_ms.len() + 1 {
            return Err(TimeseriesError::InvalidHistogram);
        }
        if bounds_ms.windows(2).any(|w| w[0] >= w[1]) {
            return Err(TimeseriesError::InvalidHistogram);
        }
        Ok(Self {
            bounds_ms,
            counts,
            sum,
            count,
        })
    }

    /// Ascending upper bounds in milliseconds (excluding `+Inf`).
    pub fn bounds_ms(&self) -> &[u64] {
        &self.bounds_ms
    }

    /// Non-cumulative per-bucket counts (length = `bounds_ms.len() + 1`, last is `+Inf`).
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }

    /// Sum of all observed values.
    pub fn sum(&self) -> u64 {
        self.sum
    }

    /// Total observation count.
    pub fn count(&self) -> u64 {
        self.count
    }
}

/// Typed sample value stored per bucket.
#[derive(Clone, Debug, PartialEq)]
pub enum SampleValue {
    /// Additive integer counter delta.
    Counter(u64),
    /// Bucketed gauge summary.
    Gauge(GaugeAggregate),
    /// Bucketed latency histogram.
    Histogram(HistogramValue),
}

impl SampleValue {
    /// Returns the metric kind corresponding to this sample value.
    pub fn kind(&self) -> MetricKind {
        match self {
            Self::Counter(_) => MetricKind::Counter,
            Self::Gauge(_) => MetricKind::Gauge,
            Self::Histogram(_) => MetricKind::Histogram,
        }
    }
}

/// Time-series compaction window resolution.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Resolution {
    /// 1-minute buckets.
    Minute,
    /// 1-hour buckets.
    Hour,
    /// 1-day (UTC) buckets.
    Day,
    /// 1-month (UTC calendar month) buckets.
    Month,
}

impl Resolution {
    /// Wire/storage identifier (`1m`, `1h`, `1d`, `1mo`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minute => "1m",
            Self::Hour => "1h",
            Self::Day => "1d",
            Self::Month => "1mo",
        }
    }

    /// Next coarser compaction target, or `None` at `Month`.
    pub fn next_coarser(self) -> Option<Self> {
        match self {
            Self::Minute => Some(Self::Hour),
            Self::Hour => Some(Self::Day),
            Self::Day => Some(Self::Month),
            Self::Month => None,
        }
    }

    /// Representative bucket duration in seconds for rate calculations.
    pub fn duration_hint_secs(self) -> u64 {
        match self {
            Self::Minute => 60,
            Self::Hour => 3_600,
            Self::Day => 86_400,
            Self::Month => 2_592_000,
        }
    }
}

/// Retention TTL per resolution window (in seconds).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RetentionPolicy {
    pub minute_secs: u64,
    pub hour_secs: u64,
    pub day_secs: u64,
    pub month_secs: Option<u64>,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            minute_secs: 48 * 3_600,
            hour_secs: 90 * 86_400,
            day_secs: 730 * 86_400,
            month_secs: None,
        }
    }
}
