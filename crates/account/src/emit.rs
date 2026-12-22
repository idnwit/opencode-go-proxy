//! Shared time-series point construction for the account core.
//!
//! Metric names, label keys, and label values are validated through the
//! metrics engine's bounded types; invalid input skips the point with a
//! warning rather than failing ingestion — a malformed upstream model id
//! must never take down metering of everything else.

use std::collections::HashMap;

use ocp_metrics_engine::{IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey};
use ocp_storage_contract::StoredUpstreamKey;

const MAX_LABEL_VALUE_LEN: usize = 128;

/// Pushes one time-series point, skipping invalid metric or label input.
pub(crate) fn push_point(
    out: &mut Vec<IngestPoint>,
    metric_name: &str,
    raw_labels: &[(&str, &str)],
    timestamp_unix_s: u64,
    value: SampleValue,
) {
    let metric = match MetricName::new(metric_name) {
        Ok(metric) => metric,
        Err(error) => {
            tracing::warn!(metric = metric_name, error = %error, "skipping invalid time-series metric");
            return;
        }
    };
    let mut labels = Vec::with_capacity(raw_labels.len());
    for (key, raw_value) in raw_labels {
        let sanitized = sanitize_label_value(raw_value);
        match Label::new(key, sanitized) {
            Ok(label) => labels.push(label),
            Err(error) => {
                tracing::warn!(
                    metric = metric_name,
                    label_key = key,
                    error = %error,
                    "skipping time-series point with invalid label"
                );
                return;
            }
        }
    }
    let label_set = match LabelSet::new(labels) {
        Ok(set) => set,
        Err(error) => {
            tracing::warn!(
                metric = metric_name,
                error = %error,
                "skipping time-series point with invalid label set"
            );
            return;
        }
    };
    out.push(IngestPoint {
        series: SeriesKey::new(metric, label_set),
        timestamp_unix_s,
        value,
    });
}

/// Provider label of a key id absent from storage.
///
/// A deleted key keeps reporting until the proxy applies the next sync
/// response, and requests in flight may finish later still. Those events are
/// real, so they are kept, but attributing them to any real provider would be
/// a guess.
const UNKNOWN_PROVIDER: &str = "unknown";

/// Key id to provider lookup over one round's single key listing.
pub(crate) struct KeyProviders<'a>(HashMap<&'a str, &'a str>);

impl<'a> KeyProviders<'a> {
    pub(crate) fn new(stored: &'a [StoredUpstreamKey]) -> Self {
        Self(
            stored
                .iter()
                .map(|key| (key.id().as_str(), key.provider()))
                .collect(),
        )
    }

    /// Returns the stored provider of one key, or [`UNKNOWN_PROVIDER`].
    pub(crate) fn of(&self, key_id: &str) -> &'a str {
        self.0.get(key_id).copied().unwrap_or(UNKNOWN_PROVIDER)
    }
}

/// Pushes one counter point; zero deltas carry no information and are skipped.
pub(crate) fn push_counter_point(
    out: &mut Vec<IngestPoint>,
    metric_name: &str,
    raw_labels: &[(&str, &str)],
    timestamp_unix_s: u64,
    value: u64,
) {
    if value == 0 {
        return;
    }
    push_point(
        out,
        metric_name,
        raw_labels,
        timestamp_unix_s,
        SampleValue::Counter(value),
    );
}

/// Strips control characters and enforces the label-value length bound.
pub(crate) fn sanitize_label_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_LABEL_VALUE_LEN));
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > MAX_LABEL_VALUE_LEN {
            break;
        }
        out.push(ch);
    }
    out
}
