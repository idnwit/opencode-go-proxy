use std::collections::BTreeMap;

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, MicroUsd, UsageCounters, UsageRecord, UsageRecordId, utc_day_key,
};
use ocp_storage_contract::{
    RollupKeyRef, StorageError, UsageAggregate, UsageFold, UsageQuery, UsageRollupDelta,
    UsageStore, protocol_key,
};

use crate::{
    SqlStorage, codec,
    error::map_error,
    models::{UsageRollupBatchRow, UsageRollupRow, UsageRow},
    row_lock::{MAX_WRITE_ATTEMPTS, lock_row},
    storage::begin_tx,
};

fn usage_from_row(row: UsageRow) -> Result<UsageRecord, StorageError> {
    let protocol = codec::decode_protocol(&row.protocol)?;
    let status = codec::decode_usage_status(&row.status)?;
    let attribution = Attribution::new(
        UserId::new(row.user_id),
        DownstreamKeyId::new(row.downstream_key_id),
        KeyId::new(row.upstream_key_id),
        SessionId::new(row.session_id),
    );
    Ok(UsageRecord::from_parts(
        UsageRecordId::new(row.id),
        row.timestamp_unix_ms,
        attribution,
        protocol,
        row.model,
        row.input_tokens,
        row.output_tokens,
        row.reasoning_tokens,
        row.cache_read_tokens,
        row.cache_write_tokens,
        row.cost_micro_usd.map(MicroUsd::new),
        row.billing_source,
        row.allowance,
        status,
        row.first_byte_ms,
        row.total_ms,
    ))
}

fn fold_deltas(deltas: &[UsageRollupDelta]) -> BTreeMap<RollupKeyRef<'_>, UsageCounters> {
    let mut folded = BTreeMap::<RollupKeyRef<'_>, UsageCounters>::new();
    for delta in deltas {
        folded
            .entry(delta.key())
            .or_default()
            .merge(delta.counters());
    }
    folded
}

/// Reads one rollup row for a merge, holding its row lock where the backend has one.
async fn read_rollup_locked(
    tx: &mut dyn toasty::Executor,
    key: &RollupKeyRef<'_>,
) -> Result<Option<UsageRollupRow>, StorageError> {
    let RollupKeyRef {
        utc_day,
        user_id,
        downstream_key_id,
        provider,
        model,
        protocol,
    } = *key;
    let lock_key = [
        ("utc_day", utc_day.into()),
        ("user_id", user_id.into()),
        ("downstream_key_id", downstream_key_id.into()),
        ("provider", provider.into()),
        ("model", model.into()),
        ("protocol", protocol.into()),
    ];
    if !lock_row(&mut *tx, "usage_rollups", &lock_key).await? {
        return Ok(None);
    }
    let fields = UsageRollupRow::fields();
    let filter = fields
        .utc_day()
        .eq(utc_day)
        .and(fields.user_id().eq(user_id))
        .and(fields.downstream_key_id().eq(downstream_key_id))
        .and(fields.provider().eq(provider))
        .and(fields.model().eq(model))
        .and(fields.protocol().eq(protocol));
    UsageRollupRow::all()
        .filter(filter)
        .first()
        .exec(tx)
        .await
        .map_err(map_error)
}

async fn add_to_rollup(
    tx: &mut dyn toasty::Executor,
    mut row: UsageRollupRow,
    counters: &UsageCounters,
) -> Result<(), StorageError> {
    let mut sums = row.counters();
    sums.merge(counters);
    row.update()
        .requests(sums.requests)
        .incomplete_requests(sums.incomplete_requests)
        .failed_requests(sums.failed_requests)
        .input_tokens(sums.input_tokens)
        .output_tokens(sums.output_tokens)
        .reasoning_tokens(sums.reasoning_tokens)
        .cache_read_tokens(sums.cache_read_tokens)
        .cache_write_tokens(sums.cache_write_tokens)
        .cost_micro_usd(sums.cost_micro_usd)
        .allowance(sums.allowance)
        .first_byte_ms_sum(sums.first_byte_ms_sum)
        .first_byte_count(sums.first_byte_count)
        .total_ms_sum(sums.total_ms_sum)
        .gen_ms_sum(sums.gen_ms_sum)
        .gen_output_tokens(sums.gen_output_tokens)
        .cost_known_requests(sums.cost_known_requests)
        .exec(tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

async fn insert_rollup(
    tx: &mut dyn toasty::Executor,
    key: &RollupKeyRef<'_>,
    counters: &UsageCounters,
) -> Result<(), StorageError> {
    UsageRollupRow::create()
        .utc_day(key.utc_day)
        .user_id(key.user_id)
        .downstream_key_id(key.downstream_key_id)
        .provider(key.provider)
        .model(key.model)
        .protocol(key.protocol)
        .requests(counters.requests)
        .incomplete_requests(counters.incomplete_requests)
        .failed_requests(counters.failed_requests)
        .input_tokens(counters.input_tokens)
        .output_tokens(counters.output_tokens)
        .reasoning_tokens(counters.reasoning_tokens)
        .cache_read_tokens(counters.cache_read_tokens)
        .cache_write_tokens(counters.cache_write_tokens)
        .cost_micro_usd(counters.cost_micro_usd)
        .allowance(counters.allowance)
        .first_byte_ms_sum(counters.first_byte_ms_sum)
        .first_byte_count(counters.first_byte_count)
        .total_ms_sum(counters.total_ms_sum)
        .gen_ms_sum(counters.gen_ms_sum)
        .gen_output_tokens(counters.gen_output_tokens)
        .cost_known_requests(counters.cost_known_requests)
        .exec(tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

impl UsageStore for SqlStorage {
    async fn append_usage(&self, record: UsageRecord) -> Result<(), StorageError> {
        let attribution = record.attribution();
        let mut db = self.db();
        UsageRow::create()
            .id(record.id().as_str())
            .timestamp_unix_ms(record.timestamp_unix_ms())
            .user_id(attribution.user_id().as_str())
            .downstream_key_id(attribution.downstream_key_id().as_str())
            .upstream_key_id(attribution.upstream_key_id().as_str())
            .session_id(attribution.session_id().as_str())
            .protocol(protocol_key(record.protocol()))
            .model(record.model().map(str::to_owned))
            .input_tokens(record.input_tokens())
            .output_tokens(record.output_tokens())
            .reasoning_tokens(record.reasoning_tokens())
            .cache_read_tokens(record.cache_read_tokens())
            .cache_write_tokens(record.cache_write_tokens())
            .cost_micro_usd(record.cost().map(|cost| cost.value()))
            .billing_source(record.billing_source().map(str::to_owned))
            .allowance(record.allowance())
            .status(codec::encode_usage_status(record.status()))
            .first_byte_ms(record.first_byte_ms())
            .total_ms(record.total_ms())
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        Ok(())
    }

    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        let mut db = self.db();
        let fields = UsageRow::fields();
        let filter = fields
            .timestamp_unix_ms()
            .ge(query.from_unix_ms())
            .and(fields.timestamp_unix_ms().lt(query.to_unix_ms()));
        let filter = match query.user_id() {
            Some(user) => filter.and(fields.user_id().eq(user.as_str())),
            None => filter,
        };
        let rows = UsageRow::all()
            .filter(filter)
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let mut fold = UsageFold::new(query.group());
        for row in rows {
            fold.add_record(&usage_from_row(row)?);
        }
        let from_day = utc_day_key(query.from_unix_ms());
        let to_day = utc_day_key(query.to_unix_ms().saturating_sub(1));
        let rollup_fields = UsageRollupRow::fields();
        let rollup_filter = rollup_fields
            .utc_day()
            .ge(from_day)
            .and(rollup_fields.utc_day().le(to_day));
        let rollup_filter = match query.user_id() {
            Some(user) => rollup_filter.and(rollup_fields.user_id().eq(user.as_str())),
            None => rollup_filter,
        };
        let rollup_rows = UsageRollupRow::all()
            .filter(rollup_filter)
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        for row in &rollup_rows {
            fold.add_rollup(&row.key(), &row.counters());
        }
        Ok(fold.finish())
    }

    async fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let bounded = limit.min(i64::MAX as usize);
        let mut db = self.db();
        let rows = UsageRow::filter_by_user_id(user.as_str())
            .order_by((
                UsageRow::fields().timestamp_unix_ms().desc(),
                UsageRow::fields().id().desc(),
            ))
            .limit(bounded)
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        rows.into_iter().map(usage_from_row).collect()
    }

    async fn upsert_usage_rollups(
        &self,
        batch_id: &str,
        deltas: &[UsageRollupDelta],
    ) -> Result<bool, StorageError> {
        for _ in 1..MAX_WRITE_ATTEMPTS {
            match self.try_upsert_usage_rollups(batch_id, deltas).await {
                Err(StorageError::Conflict) => {}
                done => return done,
            }
        }
        self.try_upsert_usage_rollups(batch_id, deltas).await
    }
}

impl SqlStorage {
    async fn try_upsert_usage_rollups(
        &self,
        batch_id: &str,
        deltas: &[UsageRollupDelta],
    ) -> Result<bool, StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing_batch = UsageRollupBatchRow::filter_by_batch_id(batch_id)
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        if existing_batch.is_some() {
            return Ok(false);
        }
        UsageRollupBatchRow::create()
            .batch_id(batch_id)
            .delta_count(deltas.len() as u64)
            .exec(&mut tx)
            .await
            .map_err(map_error)?;

        for (key, counters) in fold_deltas(deltas) {
            match read_rollup_locked(&mut tx, &key).await? {
                Some(row) => add_to_rollup(&mut tx, row, &counters).await?,
                None => insert_rollup(&mut tx, &key, &counters).await?,
            }
        }

        tx.commit().await.map_err(map_error)?;
        Ok(true)
    }
}
