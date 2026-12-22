use std::collections::BTreeMap;

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId};
use ocp_storage_contract::{
    StorageError, UsageAggregate, UsageQuery, UsageRollupDelta, UsageStore, utc_day_key,
};

use crate::{
    SqlStorage,
    aggregate::aggregate,
    codec,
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

/// Rollup primary key: day, user, downstream key, provider, model, protocol.
type RollupFoldKey<'a> = (&'a str, &'a str, &'a str, &'a str, &'a str, &'a str);

/// One rollup row's counters, in `UsageRollupRow` column order.
type RollupCounts = [u64; 16];

fn fold_deltas(deltas: &[UsageRollupDelta]) -> BTreeMap<RollupFoldKey<'_>, RollupCounts> {
    let mut folded: BTreeMap<RollupFoldKey<'_>, RollupCounts> = BTreeMap::new();
    for delta in deltas {
        let key = (
            delta.utc_day(),
            delta.user_id().as_str(),
            delta.downstream_key_id().as_str(),
            delta.provider(),
            delta.model().unwrap_or_default(),
            codec::encode_protocol(delta.protocol()),
        );
        let acc = folded.entry(key).or_insert([0; 16]);
        acc[0] = acc[0].saturating_add(delta.requests());
        acc[1] = acc[1].saturating_add(delta.incomplete_requests());
        acc[2] = acc[2].saturating_add(delta.failed_requests());
        acc[3] = acc[3].saturating_add(delta.input_tokens());
        acc[4] = acc[4].saturating_add(delta.output_tokens());
        acc[5] = acc[5].saturating_add(delta.reasoning_tokens());
        acc[6] = acc[6].saturating_add(delta.cache_read_tokens());
        acc[7] = acc[7].saturating_add(delta.cache_write_tokens());
        acc[8] = acc[8].saturating_add(delta.cost_micro_usd());
        acc[9] = acc[9].saturating_add(delta.allowance());
        acc[10] = acc[10].saturating_add(delta.first_byte_ms_sum());
        acc[11] = acc[11].saturating_add(delta.first_byte_count());
        acc[12] = acc[12].saturating_add(delta.total_ms_sum());
        acc[13] = acc[13].saturating_add(delta.gen_ms_sum());
        acc[14] = acc[14].saturating_add(delta.gen_output_tokens());
        acc[15] = acc[15].saturating_add(delta.cost_known_requests());
    }
    folded
}

/// Reads one rollup row for a merge, holding its row lock where the backend has one.
async fn read_rollup_locked(
    tx: &mut dyn toasty::Executor,
    key: &RollupFoldKey<'_>,
) -> Result<Option<UsageRollupRow>, StorageError> {
    let (utc_day, user_id, downstream_key_id, provider, model, protocol) = *key;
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
    counts: RollupCounts,
) -> Result<(), StorageError> {
    let requests = row.requests.saturating_add(counts[0]);
    let incomplete_requests = row.incomplete_requests.saturating_add(counts[1]);
    let failed_requests = row.failed_requests.saturating_add(counts[2]);
    let input_tokens = row.input_tokens.saturating_add(counts[3]);
    let output_tokens = row.output_tokens.saturating_add(counts[4]);
    let reasoning_tokens = row.reasoning_tokens.saturating_add(counts[5]);
    let cache_read_tokens = row.cache_read_tokens.saturating_add(counts[6]);
    let cache_write_tokens = row.cache_write_tokens.saturating_add(counts[7]);
    let cost_micro_usd = row.cost_micro_usd.saturating_add(counts[8]);
    let allowance = row.allowance.saturating_add(counts[9]);
    let first_byte_ms_sum = row.first_byte_ms_sum.saturating_add(counts[10]);
    let first_byte_count = row.first_byte_count.saturating_add(counts[11]);
    let total_ms_sum = row.total_ms_sum.saturating_add(counts[12]);
    let gen_ms_sum = row.gen_ms_sum.saturating_add(counts[13]);
    let gen_output_tokens = row.gen_output_tokens.saturating_add(counts[14]);
    let cost_known_requests = row.cost_known_requests.saturating_add(counts[15]);
    row.update()
        .requests(requests)
        .incomplete_requests(incomplete_requests)
        .failed_requests(failed_requests)
        .input_tokens(input_tokens)
        .output_tokens(output_tokens)
        .reasoning_tokens(reasoning_tokens)
        .cache_read_tokens(cache_read_tokens)
        .cache_write_tokens(cache_write_tokens)
        .cost_micro_usd(cost_micro_usd)
        .allowance(allowance)
        .first_byte_ms_sum(first_byte_ms_sum)
        .first_byte_count(first_byte_count)
        .total_ms_sum(total_ms_sum)
        .gen_ms_sum(gen_ms_sum)
        .gen_output_tokens(gen_output_tokens)
        .cost_known_requests(cost_known_requests)
        .exec(tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

async fn insert_rollup(
    tx: &mut dyn toasty::Executor,
    key: RollupFoldKey<'_>,
    counts: RollupCounts,
) -> Result<(), StorageError> {
    let (utc_day, user_id, downstream_key_id, provider, model, protocol) = key;
    UsageRollupRow::create()
        .utc_day(utc_day)
        .user_id(user_id)
        .downstream_key_id(downstream_key_id)
        .provider(provider)
        .model(model)
        .protocol(protocol)
        .requests(counts[0])
        .incomplete_requests(counts[1])
        .failed_requests(counts[2])
        .input_tokens(counts[3])
        .output_tokens(counts[4])
        .reasoning_tokens(counts[5])
        .cache_read_tokens(counts[6])
        .cache_write_tokens(counts[7])
        .cost_micro_usd(counts[8])
        .allowance(counts[9])
        .first_byte_ms_sum(counts[10])
        .first_byte_count(counts[11])
        .total_ms_sum(counts[12])
        .gen_ms_sum(counts[13])
        .gen_output_tokens(counts[14])
        .cost_known_requests(counts[15])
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
            .protocol(codec::encode_protocol(record.protocol()))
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
        let records = rows
            .into_iter()
            .map(usage_from_row)
            .collect::<Result<Vec<_>, _>>()?;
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
        Ok(aggregate(&records, &rollup_rows, query.group()))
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

        for (key, counts) in fold_deltas(deltas) {
            match read_rollup_locked(&mut tx, &key).await? {
                Some(row) => add_to_rollup(&mut tx, row, counts).await?,
                None => insert_rollup(&mut tx, key, counts).await?,
            }
        }

        tx.commit().await.map_err(map_error)?;
        Ok(true)
    }
}
