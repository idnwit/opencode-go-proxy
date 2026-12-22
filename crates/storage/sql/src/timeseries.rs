mod codec;
mod compact;
mod write;

#[cfg(all(test, feature = "sqlite"))]
mod tests;

use std::collections::BTreeMap;

use ocp_metrics_engine::{
    CompactionReport, IngestPoint, LabelSet, MetricName, QueryPlan, RangeFold, RangeQuery,
    TimeSeriesStream, plan_compaction,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};

use crate::SqlStorage;
use crate::error::map_error;
use crate::models::{TsSampleRow, TsSeriesRow};
use crate::row_lock::MAX_WRITE_ATTEMPTS;
use crate::storage::begin_tx;
use codec::{decode_labels, decode_sample};
use compact::{compact_chunk, prune_expired_batches};

pub(crate) use write::ingest_batch_tx;

/// Series ids bound per sample query. Below every backend's bind limit
/// (SQLite 32766, PostgreSQL and MySQL 65535) yet large enough that one
/// consistent statement serves any realistic series count.
const QUERY_SERIES_CHUNK: usize = 10_000;

/// Returns the output labels of every stored series the query selects, by id.
fn match_series_rows(
    series_rows: Vec<TsSeriesRow>,
    fold: &RangeFold<'_>,
) -> Result<BTreeMap<String, LabelSet>, StorageError> {
    let mut matched = BTreeMap::new();
    for row in series_rows {
        MetricName::new(&row.metric).map_err(|_| StorageError::Unavailable)?;
        if let Some(projected) = fold.project(&decode_labels(&row.labels_encoded)?) {
            matched.insert(row.series_id, projected);
        }
    }
    Ok(matched)
}

async fn samples_in_range(
    executor: &mut dyn toasty::Executor,
    plan: QueryPlan,
    series_ids: &[&String],
) -> Result<Vec<TsSampleRow>, StorageError> {
    let fields = TsSampleRow::fields();
    let ids: Vec<String> = series_ids.iter().map(|id| (*id).clone()).collect();
    TsSampleRow::all()
        .filter(
            fields
                .resolution()
                .eq(plan.resolution.as_str())
                .and(fields.bucket_ts().ge(plan.from_unix_s))
                .and(fields.bucket_ts().lt(plan.to_unix_s))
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
        let mut fold = RangeFold::new(query).map_err(|_| StorageError::InvalidInput)?;

        let mut db = self.db();
        let series_rows = TsSeriesRow::filter_by_metric(query.metric.as_str())
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let matched_series = match_series_rows(series_rows, &fold)?;

        // Ordered ids and rows keep each bucket's samples in series order, so
        // floating-point gauge sums do not depend on the query plan.
        let series_ids: Vec<&String> = matched_series.keys().collect();
        for chunk in series_ids.chunks(QUERY_SERIES_CHUNK) {
            for row in samples_in_range(&mut db, fold.plan(), chunk).await? {
                if let Some(labels) = matched_series.get(&row.series_id) {
                    fold.add(labels, row.bucket_ts, decode_sample(&row)?);
                }
            }
        }

        fold.finish().map_err(|_| StorageError::InvalidInput)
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
