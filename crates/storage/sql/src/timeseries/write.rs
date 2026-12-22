//! Transactional batch ingest.

use std::collections::BTreeMap;

use ocp_metrics_engine::{
    IngestPoint, Resolution, SampleValue, SeriesKey, TimeseriesError, align_bucket_start,
    merge_sample,
};
use ocp_storage_contract::StorageError;

use super::codec::{decode_sample, encode_labels, encode_sample, series_id_for};
use super::compact::FoldedPoints;
use crate::error::map_error;
use crate::models::{TsBatchRow, TsSampleRow, TsSeriesRow};
use crate::row_lock::lock_row;

const MAX_BATCH_ID_LEN: usize = 128;

/// Reads one sample for a merge, holding its row lock where the backend has one.
async fn read_sample_locked(
    tx: &mut dyn toasty::Executor,
    resolution: Resolution,
    bucket_ts: u64,
    series_id: &str,
) -> Result<Option<TsSampleRow>, StorageError> {
    let key = [
        ("resolution", resolution.as_str().into()),
        ("bucket_ts", bucket_ts.into()),
        ("series_id", series_id.into()),
    ];
    if !lock_row(tx, "ts_samples", &key).await? {
        return Ok(None);
    }
    let fields = TsSampleRow::fields();
    TsSampleRow::all()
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
        .map_err(map_error)
}

pub(super) async fn upsert_sample(
    tx: &mut dyn toasty::Executor,
    resolution: Resolution,
    bucket_ts: u64,
    series_id: &str,
    incoming: &SampleValue,
    merge_error_status: StorageError,
) -> Result<(), StorageError> {
    match read_sample_locked(tx, resolution, bucket_ts, series_id).await? {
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

fn fold_points(points: &[IngestPoint]) -> Result<FoldedPoints<'_>, StorageError> {
    let mut series_by_id: BTreeMap<String, &SeriesKey> = BTreeMap::new();
    let mut folded: BTreeMap<(u64, String), SampleValue> = BTreeMap::new();
    for point in points {
        let sid = series_id_for(&point.series);
        series_by_id.entry(sid.clone()).or_insert(&point.series);
        let bucket_ts = align_bucket_start(point.timestamp_unix_s, Resolution::Minute);
        match folded.get_mut(&(bucket_ts, sid.clone())) {
            Some(existing) => {
                *existing =
                    merge_sample(existing, &point.value).map_err(|_| StorageError::InvalidInput)?;
            }
            None => {
                folded.insert((bucket_ts, sid), point.value.clone());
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

    for ((bucket_ts, sid), value) in folded {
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

pub(super) type CompactionFold = (BTreeMap<(String, u64), SampleValue>, Vec<(u64, String)>);
