//! `UsageStore` implementation: append-only records with query-time aggregation.

use std::collections::BTreeMap;

use ocp_kernel_accounts::UserId;
use ocp_kernel_metering::{UsageRecord, UsageStatus};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{
    DEFAULT_PROVIDER, StorageError, UsageAggregate, UsageGroup, UsageQuery, UsageRollupDelta,
    UsageStore,
};

use crate::{
    InMemoryStorage, rebuild,
    state::{MAX_USAGE_RECORDS, RollupKey, RollupTotals},
};

/// Milliseconds per UTC day for day-group bucketing.
const DAY_MS: u64 = 86_400_000;

/// Returns whether a Gregorian year is a leap year.
fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Formats the UTC calendar date of a Unix millisecond timestamp as `YYYY-MM-DD`.
///
/// Any window of 400 consecutive years carries exactly 97 leap years, so
/// 146097-day cycles peel off first and the residue walks years then months.
fn utc_day_key(unix_ms: u64) -> String {
    let mut remaining = i64::try_from(unix_ms / DAY_MS).unwrap_or(i64::MAX);
    let cycles = remaining / 146_097;
    let mut year = 1970 + cycles * 400;
    remaining -= cycles * 146_097;
    loop {
        let year_len = if is_leap_year(year) { 366 } else { 365 };
        if remaining < year_len {
            break;
        }
        remaining -= year_len;
        year += 1;
    }
    let mut month = 1i64;
    loop {
        let month_len = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            _ if is_leap_year(year) => 29,
            _ => 28,
        };
        if remaining < month_len {
            break;
        }
        remaining -= month_len;
        month += 1;
    }
    format!("{year:04}-{month:02}-{day:02}", day = remaining + 1)
}

/// Running sums for one aggregation group.
#[derive(Default)]
struct Accumulator {
    provider: Option<String>,
    requests: u64,
    incomplete_requests: u64,
    failed_requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    cost_micro_usd: u64,
    allowance: u64,
    first_byte_ms_sum: u64,
    first_byte_count: u64,
    total_ms_sum: u64,
    gen_ms_sum: u64,
    gen_output_tokens: u64,
    cost_known_requests: u64,
}

impl Accumulator {
    fn set_provider(&mut self, provider: &str) {
        if self.provider.is_none() {
            self.provider = Some(provider.to_owned());
        }
    }

    /// Adds one record to the running sums.
    ///
    /// The admin contract (`docs/specs/core/05-admin-api.md`, usage stats)
    /// counts only completed and incomplete exchanges as requests; failed
    /// exchanges still contribute the usage they reported — tokens, cost,
    /// and allowance were consumed upstream — but never the request count.
    fn add(&mut self, record: &UsageRecord) {
        self.set_provider(DEFAULT_PROVIDER);
        match record.status() {
            UsageStatus::Completed => {
                self.requests = self.requests.saturating_add(1);
            }
            UsageStatus::Incomplete => {
                self.requests = self.requests.saturating_add(1);
                self.incomplete_requests = self.incomplete_requests.saturating_add(1);
            }
            UsageStatus::Failed => {
                self.failed_requests = self.failed_requests.saturating_add(1);
            }
        }
        self.input_tokens = self
            .input_tokens
            .saturating_add(record.input_tokens().unwrap_or(0));
        self.output_tokens = self
            .output_tokens
            .saturating_add(record.output_tokens().unwrap_or(0));
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(record.reasoning_tokens().unwrap_or(0));
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(record.cache_read_tokens().unwrap_or(0));
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(record.cache_write_tokens().unwrap_or(0));
        if let Some(cost) = record.cost() {
            self.cost_micro_usd = self.cost_micro_usd.saturating_add(cost.value());
            self.cost_known_requests = self.cost_known_requests.saturating_add(1);
        }
        self.allowance = self
            .allowance
            .saturating_add(record.allowance().unwrap_or(0));
        if let Some(fb) = record.first_byte_ms() {
            self.first_byte_ms_sum = self.first_byte_ms_sum.saturating_add(fb);
            self.first_byte_count = self.first_byte_count.saturating_add(1);
            if record.total_ms() > fb {
                self.gen_ms_sum = self.gen_ms_sum.saturating_add(record.total_ms() - fb);
                self.gen_output_tokens = self
                    .gen_output_tokens
                    .saturating_add(record.output_tokens().unwrap_or(0));
            }
        }
        self.total_ms_sum = self.total_ms_sum.saturating_add(record.total_ms());
    }

    fn add_rollup(&mut self, provider: &str, totals: &RollupTotals) {
        self.set_provider(provider);
        self.requests = self.requests.saturating_add(totals.requests);
        self.incomplete_requests = self
            .incomplete_requests
            .saturating_add(totals.incomplete_requests);
        self.failed_requests = self.failed_requests.saturating_add(totals.failed_requests);
        self.input_tokens = self.input_tokens.saturating_add(totals.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(totals.output_tokens);
        self.reasoning_tokens = self
            .reasoning_tokens
            .saturating_add(totals.reasoning_tokens);
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(totals.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(totals.cache_write_tokens);
        self.cost_micro_usd = self.cost_micro_usd.saturating_add(totals.cost_micro_usd);
        self.allowance = self.allowance.saturating_add(totals.allowance);
        self.first_byte_ms_sum = self
            .first_byte_ms_sum
            .saturating_add(totals.first_byte_ms_sum);
        self.first_byte_count = self
            .first_byte_count
            .saturating_add(totals.first_byte_count);
        self.total_ms_sum = self.total_ms_sum.saturating_add(totals.total_ms_sum);
        self.gen_ms_sum = self.gen_ms_sum.saturating_add(totals.gen_ms_sum);
        self.gen_output_tokens = self
            .gen_output_tokens
            .saturating_add(totals.gen_output_tokens);
        self.cost_known_requests = self
            .cost_known_requests
            .saturating_add(totals.cost_known_requests);
    }

    fn into_row(self, group: String) -> UsageAggregate {
        UsageAggregate::new(
            group,
            self.requests,
            self.input_tokens,
            self.output_tokens,
            self.cache_read_tokens,
            self.cost_micro_usd,
            self.allowance,
        )
        .with_provider(self.provider.unwrap_or_else(|| DEFAULT_PROVIDER.to_owned()))
        .with_incomplete_requests(self.incomplete_requests)
        .with_failed_requests(self.failed_requests)
        .with_reasoning_tokens(self.reasoning_tokens)
        .with_cache_write_tokens(self.cache_write_tokens)
        .with_first_byte_ms_sum(self.first_byte_ms_sum)
        .with_first_byte_count(self.first_byte_count)
        .with_total_ms_sum(self.total_ms_sum)
        .with_gen_ms_sum(self.gen_ms_sum)
        .with_gen_output_tokens(self.gen_output_tokens)
        .with_cost_known_requests(self.cost_known_requests)
    }
}

fn protocol_key(protocol: ProtocolFamily) -> &'static str {
    match protocol {
        ProtocolFamily::AnthropicMessages => "messages",
        ProtocolFamily::OpenAiResponses => "responses",
        ProtocolFamily::OpenAiChatCompletions => "chat-completions",
    }
}

/// Returns the aggregation group key for one record.
///
/// Protocol keys use the schema spellings of docs/specs/core/04-metering.md
/// (`messages` / `responses` / `chat-completions`).
fn group_key(record: &UsageRecord, group: UsageGroup) -> String {
    match group {
        UsageGroup::User => record.attribution().user_id().as_str().to_owned(),
        UsageGroup::Model => record.model().unwrap_or_default().to_owned(),
        UsageGroup::Protocol => protocol_key(record.protocol()).to_owned(),
        UsageGroup::Day => utc_day_key(record.timestamp_unix_ms()),
        UsageGroup::DownstreamKey => record.attribution().downstream_key_id().as_str().to_owned(),
        UsageGroup::DayModel => format!(
            "{}|{}",
            utc_day_key(record.timestamp_unix_ms()),
            record.model().unwrap_or_default()
        ),
        UsageGroup::Provider => DEFAULT_PROVIDER.to_owned(),
        UsageGroup::ModelProvider => {
            let model = record.model().filter(|m| !m.is_empty()).unwrap_or("—");
            format!("{model}|{DEFAULT_PROVIDER}")
        }
    }
}

fn rollup_group_key(key: &RollupKey, group: UsageGroup) -> String {
    let (utc_day, user_id, downstream_key_id, provider, model, protocol) = key;
    match group {
        UsageGroup::User => user_id.as_str().to_owned(),
        UsageGroup::Model => model.clone(),
        UsageGroup::Protocol => (*protocol).to_owned(),
        UsageGroup::Day => utc_day.clone(),
        UsageGroup::DownstreamKey => downstream_key_id.as_str().to_owned(),
        UsageGroup::DayModel => format!("{utc_day}|{model}"),
        UsageGroup::Provider => provider.clone(),
        UsageGroup::ModelProvider => {
            let model_part = if model.is_empty() {
                "—"
            } else {
                model.as_str()
            };
            format!("{model_part}|{provider}")
        }
    }
}

impl UsageStore for InMemoryStorage {
    async fn append_usage(&self, record: UsageRecord) -> Result<(), StorageError> {
        let mut state = self.write()?;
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
    }

    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        let state = self.read()?;
        let mut groups: BTreeMap<String, Accumulator> = BTreeMap::new();
        for record in &state.usage {
            let in_range = record.timestamp_unix_ms() >= query.from_unix_ms()
                && record.timestamp_unix_ms() < query.to_unix_ms();
            let user_matches = query
                .user_id()
                .is_none_or(|user| record.attribution().user_id() == user);
            if in_range && user_matches {
                groups
                    .entry(group_key(record, query.group()))
                    .or_default()
                    .add(record);
            }
        }
        let from_day = utc_day_key(query.from_unix_ms());
        let to_day = utc_day_key(query.to_unix_ms().saturating_sub(1));
        for (key, totals) in &state.usage_rollups {
            let (utc_day, user_id, _, provider, _, _) = key;
            let in_range =
                utc_day.as_str() >= from_day.as_str() && utc_day.as_str() <= to_day.as_str();
            let user_matches = query.user_id().is_none_or(|user| user_id == user);
            if in_range && user_matches {
                groups
                    .entry(rollup_group_key(key, query.group()))
                    .or_default()
                    .add_rollup(provider, totals);
            }
        }
        Ok(groups
            .into_iter()
            .map(|(group, acc)| acc.into_row(group))
            .collect())
    }

    async fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        let state = self.read()?;
        // Records append at completion but carry the request-start timestamp,
        // so insertion order is not timestamp order: newest-first must sort
        // explicitly. The record id is the deterministic tiebreak.
        let mut matching: Vec<&UsageRecord> = state
            .usage
            .iter()
            .filter(|record| record.attribution().user_id() == user)
            .collect();
        matching
            .sort_by(|a, b| (b.timestamp_unix_ms(), b.id()).cmp(&(a.timestamp_unix_ms(), a.id())));
        Ok(matching
            .into_iter()
            .take(limit)
            .map(rebuild::usage_record)
            .collect())
    }

    async fn upsert_usage_rollups(
        &self,
        batch_id: &str,
        deltas: &[UsageRollupDelta],
    ) -> Result<bool, StorageError> {
        let mut state = self.write()?;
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
            let entry = state.usage_rollups.entry(key).or_default();
            entry.requests = entry.requests.saturating_add(delta.requests());
            entry.incomplete_requests = entry
                .incomplete_requests
                .saturating_add(delta.incomplete_requests());
            entry.failed_requests = entry
                .failed_requests
                .saturating_add(delta.failed_requests());
            entry.input_tokens = entry.input_tokens.saturating_add(delta.input_tokens());
            entry.output_tokens = entry.output_tokens.saturating_add(delta.output_tokens());
            entry.reasoning_tokens = entry
                .reasoning_tokens
                .saturating_add(delta.reasoning_tokens());
            entry.cache_read_tokens = entry
                .cache_read_tokens
                .saturating_add(delta.cache_read_tokens());
            entry.cache_write_tokens = entry
                .cache_write_tokens
                .saturating_add(delta.cache_write_tokens());
            entry.cost_micro_usd = entry.cost_micro_usd.saturating_add(delta.cost_micro_usd());
            entry.allowance = entry.allowance.saturating_add(delta.allowance());
            entry.first_byte_ms_sum = entry
                .first_byte_ms_sum
                .saturating_add(delta.first_byte_ms_sum());
            entry.first_byte_count = entry
                .first_byte_count
                .saturating_add(delta.first_byte_count());
            entry.total_ms_sum = entry.total_ms_sum.saturating_add(delta.total_ms_sum());
            entry.gen_ms_sum = entry.gen_ms_sum.saturating_add(delta.gen_ms_sum());
            entry.gen_output_tokens = entry
                .gen_output_tokens
                .saturating_add(delta.gen_output_tokens());
            entry.cost_known_requests = entry
                .cost_known_requests
                .saturating_add(delta.cost_known_requests());
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::utc_day_key;

    #[test]
    fn utc_day_key_formats_known_dates() {
        let cases = [
            (0u64, "1970-01-01"),
            (86_400_000, "1970-01-02"),
            (1_704_067_200_000, "2024-01-01"),
            (1_708_560_000_000, "2024-02-22"),
            (951_782_400_000, "2000-02-29"),
        ];
        for (ms, want) in cases {
            assert_eq!(utc_day_key(ms), want, "case ms={ms}");
        }
    }
}
