//! `UsageStore` implementation: append-only records with query-time aggregation.

use std::collections::BTreeMap;

use ocp_kernel_accounts::UserId;
use ocp_kernel_metering::{UsageRecord, UsageStatus};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{StorageError, UsageAggregate, UsageGroup, UsageQuery, UsageStore};

use crate::{InMemoryStorage, rebuild, state::MAX_USAGE_RECORDS};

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
    requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cost_micro_usd: u64,
    allowance: u64,
}

impl Accumulator {
    /// Adds one record to the running sums.
    ///
    /// The admin contract (`docs/specs/core/05-admin-api.md`, usage stats)
    /// counts only completed and incomplete exchanges as requests; failed
    /// exchanges still contribute the usage they reported — tokens, cost,
    /// and allowance were consumed upstream — but never the request count.
    fn add(&mut self, record: &UsageRecord) {
        if record.status() != UsageStatus::Failed {
            self.requests = self.requests.saturating_add(1);
        }
        self.input_tokens = self
            .input_tokens
            .saturating_add(record.input_tokens().unwrap_or(0));
        self.output_tokens = self
            .output_tokens
            .saturating_add(record.output_tokens().unwrap_or(0));
        self.cache_read_tokens = self
            .cache_read_tokens
            .saturating_add(record.cache_read_tokens().unwrap_or(0));
        self.cost_micro_usd = self
            .cost_micro_usd
            .saturating_add(record.cost().map_or(0, |c| c.value()));
        self.allowance = self
            .allowance
            .saturating_add(record.allowance().unwrap_or(0));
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
        UsageGroup::Protocol => match record.protocol() {
            ProtocolFamily::AnthropicMessages => "messages".to_owned(),
            ProtocolFamily::OpenAiResponses => "responses".to_owned(),
            ProtocolFamily::OpenAiChatCompletions => "chat-completions".to_owned(),
        },
        UsageGroup::Day => utc_day_key(record.timestamp_unix_ms()),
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
