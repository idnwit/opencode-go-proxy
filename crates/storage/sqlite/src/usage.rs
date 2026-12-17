use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId};
use ocp_storage_contract::{StorageError, UsageAggregate, UsageQuery, UsageStore};

use crate::{SqliteStorage, aggregate::aggregate, codec, error::map_error, models::UsageRow};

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

impl UsageStore for SqliteStorage {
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
        Ok(aggregate(&records, query.group()))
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
}
