mod codec;
mod compact;
mod reduce;
mod write;

#[cfg(all(test, feature = "sqlite"))]
mod tests;

use std::collections::BTreeMap;

use ocp_metrics_engine::{
    CompactionReport, IngestPoint, LabelSet, RangeQuery, Resolution, SampleValue, TimeSeriesStream,
    auto_resolution, plan_compaction,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};

use crate::SqlStorage;
use crate::error::map_error;
use crate::models::{TsSampleRow, TsSeriesRow};
use crate::row_lock::MAX_WRITE_ATTEMPTS;
use crate::storage::begin_tx;
use codec::decode_sample;
use compact::{compact_chunk, prune_expired_batches};
use reduce::{build_streams, match_series_rows, validate_range_query};

pub(crate) use write::ingest_batch_tx;

/// Series ids bound per sample query. Below every backend's bind limit
/// (SQLite 32766, PostgreSQL and MySQL 65535) yet large enough that one
/// consistent statement serves any realistic series count.
const QUERY_SERIES_CHUNK: usize = 10_000;

async fn samples_in_range(
    executor: &mut dyn toasty::Executor,
    query: &RangeQuery,
    resolution: Resolution,
    series_ids: &[&String],
) -> Result<Vec<TsSampleRow>, StorageError> {
    let fields = TsSampleRow::fields();
    let ids: Vec<String> = series_ids.iter().map(|id| (*id).clone()).collect();
    TsSampleRow::all()
        .filter(
            fields
                .resolution()
                .eq(resolution.as_str())
                .and(fields.bucket_ts().ge(query.from_unix_s))
                .and(fields.bucket_ts().lt(query.to_unix_s))
                .and(fields.series_id().in_list(ids)),
        )
        .order_by(TsSampleRow::fields().series_id().asc())
        .exec(executor)
        .await
        .map_err(map_error)
}

impl SqlStorage {
    async fn try_ingest_batch(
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
}

impl TimeSeriesStore for SqlStorage {
    async fn ingest_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
    ) -> Result<bool, StorageError> {
        for _ in 1..MAX_WRITE_ATTEMPTS {
            match self.try_ingest_batch(batch_id, now_unix_s, points).await {
                Err(StorageError::Conflict) => {}
                done => return done,
            }
        }
        self.try_ingest_batch(batch_id, now_unix_s, points).await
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

        // Ordered ids and rows keep each bucket's samples in series order, so
        // floating-point gauge sums do not depend on the query plan.
        let mut series_ids: Vec<&String> = matched_series.keys().collect();
        series_ids.sort_unstable();
        let mut grouped: BTreeMap<LabelSet, BTreeMap<u64, Vec<SampleValue>>> = BTreeMap::new();
        for chunk in series_ids.chunks(QUERY_SERIES_CHUNK) {
            for row in samples_in_range(&mut db, query, resolution, chunk).await? {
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
        }

        build_streams(grouped, query, resolution)
    }

    async fn compact_and_prune(
        &self,
        now_unix_s: u64,
        batch_ttl_s: u64,
    ) -> Result<CompactionReport, StorageError> {
        let mut db = self.db();
        let mut report = CompactionReport::default();

        // Each chunk commits its roll-up together with the deletion of its
        // sources, so stopping between any two chunks neither loses nor
        // double-counts a sample: the next pass resumes from what remains.
        // Committing releases the connection to waiting auth reads.
        for step in plan_compaction(now_unix_s) {
            loop {
                let mut tx = begin_tx(&mut db, self.dialect()).await?;
                let compacted = compact_chunk(&mut tx, &step, &mut report).await?;
                tx.commit().await.map_err(map_error)?;
                if compacted == 0 {
                    break;
                }
            }
        }

        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        prune_expired_batches(&mut tx, now_unix_s, batch_ttl_s, &mut report).await?;
        tx.commit().await.map_err(map_error)?;
        Ok(report)
    }
}
