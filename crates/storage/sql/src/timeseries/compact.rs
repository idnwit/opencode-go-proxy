//! Resolution compaction and batch-id pruning.

use std::collections::BTreeMap;

use ocp_metrics_engine::{
    CompactionReport, Resolution, SampleValue, SeriesKey, align_bucket_start, bucket_end_unix_s,
    merge_sample,
};
use ocp_storage_contract::StorageError;

use super::codec::decode_sample;
use super::write::{CompactionFold, upsert_sample};
use crate::error::map_error;
use crate::models::{TsBatchRow, TsSampleRow};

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

pub(super) type FoldedPoints<'a> = (
    BTreeMap<String, &'a SeriesKey>,
    BTreeMap<(String, u64), SampleValue>,
);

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

pub(super) async fn compact_step(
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
