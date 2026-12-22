//! `UsageStore` implementation: append-only records with query-time aggregation.

use ocp_kernel_accounts::UserId;
use ocp_kernel_metering::{UsageRecord, utc_day_key};
use ocp_storage_contract::{
    RollupKeyRef, StorageError, UsageAggregate, UsageFold, UsageQuery, UsageRollupDelta,
    UsageStore, protocol_key,
};

use crate::{
    InMemoryStorage, rebuild,
    state::{MAX_USAGE_RECORDS, RollupKey, State},
};

fn record_matches(record: &UsageRecord, query: &UsageQuery) -> bool {
    let in_range = record.timestamp_unix_ms() >= query.from_unix_ms()
        && record.timestamp_unix_ms() < query.to_unix_ms();
    let user_matches = query
        .user_id()
        .is_none_or(|user| record.attribution().user_id() == user);
    in_range && user_matches
}

fn fold_records(state: &State, query: &UsageQuery, fold: &mut UsageFold) {
    for record in &state.usage {
        if record_matches(record, query) {
            fold.add_record(record);
        }
    }
}

fn fold_rollups(state: &State, query: &UsageQuery, fold: &mut UsageFold) {
    let from_day = utc_day_key(query.from_unix_ms());
    let to_day = utc_day_key(query.to_unix_ms().saturating_sub(1));
    for (key, counters) in &state.usage_rollups {
        let (utc_day, user_id, downstream_key_id, provider, model, protocol) = key;
        let in_range = utc_day.as_str() >= from_day.as_str() && utc_day.as_str() <= to_day.as_str();
        let user_matches = query.user_id().is_none_or(|user| user_id == user);
        if in_range && user_matches {
            let key = RollupKeyRef {
                utc_day,
                user_id: user_id.as_str(),
                downstream_key_id: downstream_key_id.as_str(),
                provider,
                model,
                protocol,
            };
            fold.add_rollup(&key, counters);
        }
    }
}

impl UsageStore for InMemoryStorage {
    async fn append_usage(&self, record: UsageRecord) -> Result<(), StorageError> {
        self.write(|state| {
            if state
                .usage
                .iter()
                .any(|existing| existing.id() == record.id())
            {
                return Err(StorageError::Conflict);
            }
            if state.usage.len() >= MAX_USAGE_RECORDS {
                state.usage.pop_front();
            }
            state.usage.push_back(record);
            Ok(())
        })
    }

    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        self.read(|state| {
            let mut fold = UsageFold::new(query.group());
            fold_records(state, query, &mut fold);
            fold_rollups(state, query, &mut fold);
            Ok(fold.finish())
        })
    }

    async fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        self.read(|state| {
            // Records append at completion but carry the request-start timestamp,
            // so insertion order is not timestamp order: newest-first must sort
            // explicitly. The record id is the deterministic tiebreak.
            let mut matching: Vec<&UsageRecord> = state
                .usage
                .iter()
                .filter(|record| record.attribution().user_id() == user)
                .collect();
            matching.sort_by(|a, b| {
                (b.timestamp_unix_ms(), b.id()).cmp(&(a.timestamp_unix_ms(), a.id()))
            });
            Ok(matching
                .into_iter()
                .take(limit)
                .map(rebuild::usage_record)
                .collect())
        })
    }

    async fn upsert_usage_rollups(
        &self,
        batch_id: &str,
        deltas: &[UsageRollupDelta],
    ) -> Result<bool, StorageError> {
        self.write(|state| {
            if !state.usage_rollup_batches.insert(batch_id.to_owned()) {
                return Ok(false);
            }
            for delta in deltas {
                let key: RollupKey = (
                    delta.utc_day().to_owned(),
                    delta.user_id().clone(),
                    delta.downstream_key_id().clone(),
                    delta.provider().to_owned(),
                    delta.model().unwrap_or_default().to_owned(),
                    protocol_key(delta.protocol()),
                );
                state
                    .usage_rollups
                    .entry(key)
                    .or_default()
                    .merge(delta.counters());
            }
            Ok(true)
        })
    }
}
