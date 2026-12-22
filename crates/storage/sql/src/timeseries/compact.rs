//! Resolution compaction and batch-id pruning.

use std::collections::{BTreeMap, HashSet};

use ocp_metrics_engine::{
    CompactionReport, CompactionStep, Resolution, SampleValue, SeriesKey, align_bucket_start,
    merge_sample,
};
use ocp_storage_contract::StorageError;
use toasty::stmt::{Type, Value};

use super::codec::decode_sample;
use super::write::{CompactionFold, upsert_sample};
use crate::error::map_error;
use crate::models::{TsBatchRow, TsSampleRow};

/// Source rows rolled up per transaction, bounding how long one compaction
/// chunk holds SQLite's only connection away from inference auth reads.
pub(super) const COMPACT_CHUNK_ROWS: usize = 200;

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

/// Series by id, and merged samples by `(bucket_ts, series_id)`: the order
/// compaction locks its sources in, so ingest and compaction cannot deadlock.
pub(super) type FoldedPoints<'a> = (
    BTreeMap<String, &'a SeriesKey>,
    BTreeMap<(u64, String), SampleValue>,
);

fn fold_compaction_candidates(
    candidates: Vec<TsSampleRow>,
    dst_res: Resolution,
) -> Result<CompactionFold, StorageError> {
    let mut folded: BTreeMap<(String, u64), SampleValue> = BTreeMap::new();
    let mut to_delete = Vec::new();
    for row in candidates {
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

/// Row-locks the chunk's source samples on backends with row locks, so a late
/// ingest cannot add to a sample between its roll-up and its deletion.
///
/// Returns the locked keys, or `None` where the transaction itself excludes
/// other writers.
async fn lock_candidates(
    tx: &mut dyn toasty::Executor,
    src_res: Resolution,
    last_closed: u64,
) -> Result<Option<HashSet<(u64, String)>>, StorageError> {
    if !tx.capability().select_for_update {
        return Ok(None);
    }
    // Both interpolated values are internal: a closed tier name and a number.
    let rows = toasty::sql::query(format!(
        "SELECT bucket_ts, series_id FROM ts_samples
         WHERE resolution = '{}' AND bucket_ts <= {last_closed}
         ORDER BY bucket_ts, series_id LIMIT {COMPACT_CHUNK_ROWS} FOR UPDATE",
        src_res.as_str()
    ))
    .column_types([Type::U64, Type::String])
    .exec(tx)
    .await
    .map_err(map_error)?;
    rows.iter()
        .map(
            |row| match row.as_record().map(|record| record.as_slice()) {
                Some([Value::U64(bucket_ts), Value::String(series_id)]) => {
                    Ok((*bucket_ts, series_id.clone()))
                }
                _ => Err(StorageError::Unavailable),
            },
        )
        .collect::<Result<_, _>>()
        .map(Some)
}

/// Rolls up at most [`COMPACT_CHUNK_ROWS`] closed source samples of `step`,
/// oldest first, and deletes them; returns how many were compacted.
pub(super) async fn compact_chunk(
    tx: &mut dyn toasty::Executor,
    step: &CompactionStep,
    report: &mut CompactionReport,
) -> Result<usize, StorageError> {
    // Closed means the whole bucket ends at or before the cutoff.
    let Some(last_closed) = step.cutoff_unix_s.checked_sub(step.source.duration_secs()) else {
        return Ok(0);
    };
    let locked = lock_candidates(tx, step.source, last_closed).await?;
    let fields = TsSampleRow::fields();
    let mut candidates = TsSampleRow::all()
        .filter(
            fields
                .resolution()
                .eq(step.source.as_str())
                .and(fields.bucket_ts().le(last_closed)),
        )
        .order_by((
            TsSampleRow::fields().bucket_ts().asc(),
            TsSampleRow::fields().series_id().asc(),
        ))
        .limit(COMPACT_CHUNK_ROWS)
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    if let Some(locked) = locked {
        candidates.retain(|row| locked.contains(&(row.bucket_ts, row.series_id.clone())));
    }

    let (folded, to_delete) = fold_compaction_candidates(candidates, step.target)?;
    for ((sid, dst_bucket), sample) in folded {
        upsert_sample(
            tx,
            step.target,
            dst_bucket,
            &sid,
            &sample,
            StorageError::Unavailable,
        )
        .await?;
    }

    let compacted = to_delete.len();
    for (bucket_ts, sid) in to_delete {
        delete_sample_row(tx, step.source.as_str(), bucket_ts, &sid).await?;
    }
    report.rolled_up = report.rolled_up.saturating_add(compacted as u64);
    report.pruned_samples = report.pruned_samples.saturating_add(compacted as u64);
    Ok(compacted)
}

pub(super) async fn prune_expired_batches(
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
