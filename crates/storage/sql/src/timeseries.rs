use std::collections::{BTreeMap, HashMap};

use ocp_metrics_engine::{
    Aggregation, CompactionReport, DataPoint, GaugeAggregate, HistogramValue, IngestPoint, Label,
    LabelMatcher, LabelSet, MetricKind, MetricName, RangeQuery, Resolution, SampleValue, SeriesKey,
    TimeSeriesStream, TimeseriesError, align_bucket_start, auto_resolution, bucket_end_unix_s,
    estimate_quantile, merge_sample, plan_compaction,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};
use sha2::{Digest, Sha256};

use crate::{
    SqlStorage,
    error::map_error,
    models::{TsBatchRow, TsSampleRow, TsSeriesRow},
    storage::begin_tx,
};

const HEX: &[u8; 16] = b"0123456789abcdef";
const MAX_BATCH_ID_LEN: usize = 128;

fn series_id_for(key: &SeriesKey) -> String {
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

fn encode_labels(labels: &LabelSet) -> String {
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

fn decode_labels(encoded: &str) -> Result<LabelSet, StorageError> {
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

fn encode_sample(sample: &SampleValue) -> (&'static str, u64, u64, String) {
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

fn decode_sample(row: &TsSampleRow) -> Result<SampleValue, StorageError> {
    match row.kind.as_str() {
        "counter" => decode_counter(row),
        "gauge" => decode_gauge(row),
        "histogram" => decode_histogram(row),
        _ => Err(StorageError::Unavailable),
    }
}

async fn upsert_sample(
    tx: &mut dyn toasty::Executor,
    resolution: Resolution,
    bucket_ts: u64,
    series_id: &str,
    incoming: &SampleValue,
    merge_error_status: StorageError,
) -> Result<(), StorageError> {
    let fields = TsSampleRow::fields();
    let existing = TsSampleRow::all()
        .filter(
            fields
                .resolution()
                .eq(resolution.as_str())
                .and(fields.bucket_ts().eq(bucket_ts))
                .and(fields.series_id().eq(series_id)),
        )
        .first()
        .exec(tx)
        .await
        .map_err(map_error)?;
    match existing {
        Some(mut row) => {
            let current = decode_sample(&row)?;
            let merged = merge_sample(&current, incoming).map_err(|err| match err {
                TimeseriesError::IncompatibleMerge => merge_error_status,
                _ => StorageError::InvalidInput,
            })?;
            let (kind, count, counter_value, payload) = encode_sample(&merged);
            row.update()
                .kind(kind)
                .count(count)
                .counter_value(counter_value)
                .payload(payload)
                .exec(tx)
                .await
                .map_err(map_error)?;
        }
        None => {
            let (kind, count, counter_value, payload) = encode_sample(incoming);
            TsSampleRow::create()
                .resolution(resolution.as_str())
                .bucket_ts(bucket_ts)
                .series_id(series_id)
                .kind(kind)
                .count(count)
                .counter_value(counter_value)
                .payload(payload)
                .exec(tx)
                .await
                .map_err(map_error)?;
        }
    }
    Ok(())
}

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

async fn delete_sample_row(
    tx: &mut dyn toasty::Executor,
    resolution: &str,
    bucket_ts: u64,
    series_id: &str,
) -> Result<(), StorageError> {
    let fields = TsSampleRow::fields();
    TsSampleRow::all()
        .filter(
            fields
                .resolution()
                .eq(resolution)
                .and(fields.bucket_ts().eq(bucket_ts))
                .and(fields.series_id().eq(series_id)),
        )
        .delete()
        .exec(tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

type FoldedPoints<'a> = (
    BTreeMap<String, &'a SeriesKey>,
    BTreeMap<(String, u64), SampleValue>,
);

fn fold_points(points: &[IngestPoint]) -> Result<FoldedPoints<'_>, StorageError> {
    let mut series_by_id: BTreeMap<String, &SeriesKey> = BTreeMap::new();
    let mut folded: BTreeMap<(String, u64), SampleValue> = BTreeMap::new();
    for point in points {
        let sid = series_id_for(&point.series);
        series_by_id.entry(sid.clone()).or_insert(&point.series);
        let bucket_ts = align_bucket_start(point.timestamp_unix_s, Resolution::Minute);
        match folded.get_mut(&(sid.clone(), bucket_ts)) {
            Some(existing) => {
                *existing =
                    merge_sample(existing, &point.value).map_err(|_| StorageError::InvalidInput)?;
            }
            None => {
                folded.insert((sid, bucket_ts), point.value.clone());
            }
        }
    }
    Ok((series_by_id, folded))
}

async fn ensure_series_rows(
    tx: &mut dyn toasty::Executor,
    series_by_id: &BTreeMap<String, &SeriesKey>,
) -> Result<(), StorageError> {
    for (sid, series) in series_by_id {
        let existing_series = TsSeriesRow::filter_by_series_id(sid)
            .first()
            .exec(&mut *tx)
            .await
            .map_err(map_error)?;
        if existing_series.is_none() {
            TsSeriesRow::create()
                .series_id(sid)
                .metric(series.metric().as_str())
                .canonical_key(series.canonical_key())
                .labels_encoded(encode_labels(series.labels()))
                .exec(&mut *tx)
                .await
                .map_err(map_error)?;
        }
    }
    Ok(())
}

/// Applies one deduplicated ingest batch inside the caller's transaction.
///
/// Returns `Ok(false)` without mutating when `batch_id` was already applied.
/// Splitting the body from [`TimeSeriesStore::ingest_batch`] lets the ops
/// checkpoint port join the same transaction: batch row, sample merges, and
/// checkpoint upserts commit or roll back as one unit per
/// `docs/specs/core/06-account-service.md` sync rule 3.
pub(crate) async fn ingest_batch_tx(
    tx: &mut dyn toasty::Executor,
    batch_id: &str,
    now_unix_s: u64,
    points: &[IngestPoint],
) -> Result<bool, StorageError> {
    if batch_id.is_empty() || batch_id.len() > MAX_BATCH_ID_LEN {
        return Err(StorageError::InvalidInput);
    }
    let existing_batch = TsBatchRow::filter_by_batch_id(batch_id)
        .first()
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    if existing_batch.is_some() {
        return Ok(false);
    }

    let (series_by_id, folded) = fold_points(points)?;

    TsBatchRow::create()
        .batch_id(batch_id)
        .ingested_at_unix_s(now_unix_s)
        .point_count(points.len() as u64)
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;

    ensure_series_rows(tx, &series_by_id).await?;

    for ((sid, bucket_ts), value) in folded {
        upsert_sample(
            tx,
            Resolution::Minute,
            bucket_ts,
            &sid,
            &value,
            StorageError::InvalidInput,
        )
        .await?;
    }

    Ok(true)
}

type CompactionFold = (BTreeMap<(String, u64), SampleValue>, Vec<(u64, String)>);

fn fold_compaction_candidates(
    candidates: Vec<TsSampleRow>,
    src_res: Resolution,
    dst_res: Resolution,
    cutoff: u64,
) -> Result<CompactionFold, StorageError> {
    let mut folded: BTreeMap<(String, u64), SampleValue> = BTreeMap::new();
    let mut to_delete = Vec::new();
    for row in candidates {
        if bucket_end_unix_s(row.bucket_ts, src_res) > cutoff {
            continue;
        }
        let sample = decode_sample(&row)?;
        let dst_bucket = align_bucket_start(row.bucket_ts, dst_res);
        let key = (row.series_id.clone(), dst_bucket);
        match folded.get_mut(&key) {
            Some(existing) => {
                *existing =
                    merge_sample(existing, &sample).map_err(|_| StorageError::Unavailable)?;
            }
            None => {
                folded.insert(key, sample);
            }
        }
        to_delete.push((row.bucket_ts, row.series_id));
    }
    Ok((folded, to_delete))
}

async fn compact_step(
    tx: &mut dyn toasty::Executor,
    src_res: Resolution,
    dst_res: Resolution,
    cutoff: u64,
    report: &mut CompactionReport,
) -> Result<(), StorageError> {
    let fields = TsSampleRow::fields();
    let candidates = TsSampleRow::all()
        .filter(
            fields
                .resolution()
                .eq(src_res.as_str())
                .and(fields.bucket_ts().lt(cutoff)),
        )
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;

    let (folded, to_delete) = fold_compaction_candidates(candidates, src_res, dst_res, cutoff)?;

    for ((sid, dst_bucket), sample) in folded {
        upsert_sample(
            tx,
            dst_res,
            dst_bucket,
            &sid,
            &sample,
            StorageError::Unavailable,
        )
        .await?;
    }

    for (bucket_ts, sid) in to_delete {
        delete_sample_row(tx, src_res.as_str(), bucket_ts, &sid).await?;
        report.rolled_up = report.rolled_up.saturating_add(1);
        report.pruned_samples = report.pruned_samples.saturating_add(1);
    }
    Ok(())
}

async fn prune_expired_batches(
    tx: &mut dyn toasty::Executor,
    now_unix_s: u64,
    batch_ttl_s: u64,
    report: &mut CompactionReport,
) -> Result<(), StorageError> {
    let batch_cutoff = now_unix_s.saturating_sub(batch_ttl_s);
    let batch_fields = TsBatchRow::fields();
    let expired_batches = TsBatchRow::all()
        .filter(batch_fields.ingested_at_unix_s().le(batch_cutoff))
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    for batch in expired_batches {
        TsBatchRow::filter_by_batch_id(&batch.batch_id)
            .delete()
            .exec(&mut *tx)
            .await
            .map_err(map_error)?;
        report.pruned_batches = report.pruned_batches.saturating_add(1);
    }
    Ok(())
}

fn validate_range_query(query: &RangeQuery) -> Result<(), StorageError> {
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

fn match_series_rows(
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

fn build_streams(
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

impl TimeSeriesStore for SqlStorage {
    async fn ingest_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
    ) -> Result<bool, StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let applied = ingest_batch_tx(&mut tx, batch_id, now_unix_s, points).await?;
        tx.commit().await.map_err(map_error)?;
        Ok(applied)
    }

    async fn query_range(&self, query: &RangeQuery) -> Result<Vec<TimeSeriesStream>, StorageError> {
        validate_range_query(query)?;
        let resolution = query
            .resolution
            .unwrap_or_else(|| auto_resolution(query.to_unix_s - query.from_unix_s));

        let mut db = self.db();
        let series_rows = TsSeriesRow::filter_by_metric(query.metric.as_str())
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let matched_series = match_series_rows(series_rows, query)?;

        if matched_series.is_empty() {
            return Ok(Vec::new());
        }

        let fields = TsSampleRow::fields();
        let sample_rows = TsSampleRow::all()
            .filter(
                fields
                    .resolution()
                    .eq(resolution.as_str())
                    .and(fields.bucket_ts().ge(query.from_unix_s))
                    .and(fields.bucket_ts().lt(query.to_unix_s)),
            )
            .exec(&mut db)
            .await
            .map_err(map_error)?;

        let mut grouped: BTreeMap<LabelSet, BTreeMap<u64, Vec<SampleValue>>> = BTreeMap::new();
        for row in sample_rows {
            let Some(projected_labels) = matched_series.get(&row.series_id) else {
                continue;
            };
            let sample = decode_sample(&row)?;
            grouped
                .entry(projected_labels.clone())
                .or_default()
                .entry(row.bucket_ts)
                .or_default()
                .push(sample);
        }

        build_streams(grouped, query, resolution)
    }

    async fn compact_and_prune(
        &self,
        now_unix_s: u64,
        batch_ttl_s: u64,
    ) -> Result<CompactionReport, StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let mut report = CompactionReport::default();

        for step in plan_compaction(now_unix_s) {
            compact_step(
                &mut tx,
                step.source,
                step.target,
                step.cutoff_unix_s,
                &mut report,
            )
            .await?;
        }

        prune_expired_batches(&mut tx, now_unix_s, batch_ttl_s, &mut report).await?;

        tx.commit().await.map_err(map_error)?;
        Ok(report)
    }
}
