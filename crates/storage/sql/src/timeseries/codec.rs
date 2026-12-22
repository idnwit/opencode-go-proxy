//! Pure row codec for series ids, labels, and samples.

use ocp_metrics_engine::{GaugeAggregate, HistogramValue, Label, LabelSet, SampleValue, SeriesKey};
use ocp_storage_contract::StorageError;
use sha2::{Digest, Sha256};

use crate::models::TsSampleRow;

const HEX: &[u8; 16] = b"0123456789abcdef";

pub(super) fn series_id_for(key: &SeriesKey) -> String {
    let mut hasher = Sha256::new();
    hasher.update(key.canonical_key().as_bytes());
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(char::from(HEX[usize::from(byte >> 4)]));
        out.push(char::from(HEX[usize::from(byte & 0x0f)]));
    }
    out
}

fn escape_field(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

fn unescape_field(encoded: &str) -> Result<String, StorageError> {
    let mut out = String::with_capacity(encoded.len());
    let mut chars = encoded.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            _ => return Err(StorageError::Unavailable),
        }
    }
    Ok(out)
}

pub(super) fn encode_labels(labels: &LabelSet) -> String {
    if labels.is_empty() {
        return String::new();
    }
    labels
        .iter()
        .map(|label| {
            format!(
                "{}\t{}",
                escape_field(label.key()),
                escape_field(label.value())
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn decode_labels(encoded: &str) -> Result<LabelSet, StorageError> {
    if encoded.is_empty() {
        return Ok(LabelSet::empty());
    }
    let mut labels = Vec::new();
    for line in encoded.split('\n') {
        let mut parts = line.split('\t');
        let raw_key = parts.next().ok_or(StorageError::Unavailable)?;
        let raw_value = parts.next().ok_or(StorageError::Unavailable)?;
        if parts.next().is_some() {
            return Err(StorageError::Unavailable);
        }
        let key = unescape_field(raw_key)?;
        let value = unescape_field(raw_value)?;
        let label = Label::new(key, value).map_err(|_| StorageError::Unavailable)?;
        labels.push(label);
    }
    let expected_len = labels.len();
    let set = LabelSet::new(labels).map_err(|_| StorageError::Unavailable)?;
    if set.len() != expected_len {
        return Err(StorageError::Unavailable);
    }
    Ok(set)
}

fn join_u64(values: &[u64]) -> String {
    values
        .iter()
        .map(u64::to_string)
        .collect::<Vec<_>>()
        .join(",")
}

fn parse_u64_list(raw: &str) -> Result<Vec<u64>, StorageError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    raw.split(',')
        .map(|part| part.parse::<u64>().map_err(|_| StorageError::Unavailable))
        .collect()
}

pub(super) fn encode_sample(sample: &SampleValue) -> (&'static str, u64, u64, String) {
    match sample {
        SampleValue::Counter(value) => ("counter", 1, *value, String::new()),
        SampleValue::Gauge(gauge) => (
            "gauge",
            gauge.count,
            0,
            format!(
                "{:016x}\t{:016x}\t{:016x}\t{:016x}\t{}",
                gauge.sum.to_bits(),
                gauge.min.to_bits(),
                gauge.max.to_bits(),
                gauge.last.to_bits(),
                gauge.last_ts_unix_s
            ),
        ),
        SampleValue::Histogram(hist) => (
            "histogram",
            hist.count(),
            hist.sum(),
            format!(
                "{}\t{}",
                join_u64(hist.bounds_ms()),
                join_u64(hist.counts())
            ),
        ),
    }
}

fn parse_hex_f64(raw: &str) -> Result<f64, StorageError> {
    if raw.len() != 16 {
        return Err(StorageError::Unavailable);
    }
    let bits = u64::from_str_radix(raw, 16).map_err(|_| StorageError::Unavailable)?;
    Ok(f64::from_bits(bits))
}

fn next_part<'a>(parts: &mut impl Iterator<Item = &'a str>) -> Result<&'a str, StorageError> {
    parts.next().ok_or(StorageError::Unavailable)
}

fn decode_counter(row: &TsSampleRow) -> Result<SampleValue, StorageError> {
    if !row.payload.is_empty() {
        return Err(StorageError::Unavailable);
    }
    Ok(SampleValue::Counter(row.counter_value))
}

fn decode_gauge(row: &TsSampleRow) -> Result<SampleValue, StorageError> {
    if row.counter_value != 0 {
        return Err(StorageError::Unavailable);
    }
    let mut parts = row.payload.split('\t');
    let sum = parse_hex_f64(next_part(&mut parts)?)?;
    let min = parse_hex_f64(next_part(&mut parts)?)?;
    let max = parse_hex_f64(next_part(&mut parts)?)?;
    let last = parse_hex_f64(next_part(&mut parts)?)?;
    let last_ts_unix_s = next_part(&mut parts)?
        .parse::<u64>()
        .map_err(|_| StorageError::Unavailable)?;
    if parts.next().is_some() {
        return Err(StorageError::Unavailable);
    }
    Ok(SampleValue::Gauge(GaugeAggregate {
        count: row.count,
        sum,
        min,
        max,
        last,
        last_ts_unix_s,
    }))
}

fn decode_histogram(row: &TsSampleRow) -> Result<SampleValue, StorageError> {
    let mut parts = row.payload.split('\t');
    let raw_bounds = next_part(&mut parts)?;
    let raw_counts = next_part(&mut parts)?;
    if parts.next().is_some() || raw_counts.is_empty() {
        return Err(StorageError::Unavailable);
    }
    let bounds_ms = parse_u64_list(raw_bounds)?;
    let counts = parse_u64_list(raw_counts)?;
    let hist = HistogramValue::new(bounds_ms, counts, row.counter_value, row.count)
        .map_err(|_| StorageError::Unavailable)?;
    Ok(SampleValue::Histogram(hist))
}

pub(super) fn decode_sample(row: &TsSampleRow) -> Result<SampleValue, StorageError> {
    match row.kind.as_str() {
        "counter" => decode_counter(row),
        "gauge" => decode_gauge(row),
        "histogram" => decode_histogram(row),
        _ => Err(StorageError::Unavailable),
    }
}
