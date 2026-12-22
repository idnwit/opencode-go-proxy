mod codec;
mod compact;
mod reduce;
mod write;

use std::collections::BTreeMap;

use ocp_metrics_engine::{
    CompactionReport, IngestPoint, LabelSet, RangeQuery, SampleValue, TimeSeriesStream,
    auto_resolution, plan_compaction,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};

use crate::SqlStorage;
use crate::error::map_error;
use crate::models::{TsSampleRow, TsSeriesRow};
use crate::storage::begin_tx;
use codec::decode_sample;
use compact::{compact_step, prune_expired_batches};
use reduce::{build_streams, match_series_rows, validate_range_query};

pub(crate) use write::ingest_batch_tx;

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
