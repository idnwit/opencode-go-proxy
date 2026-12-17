use std::collections::BTreeMap;

use ocp_kernel_metering::{UsageRecord, UsageStatus};
use ocp_storage_contract::{DEFAULT_PROVIDER, UsageAggregate, UsageGroup};

use crate::{codec, models::UsageRollupRow};

const DAY_MS: u64 = 86_400_000;

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub(crate) fn utc_day_key(unix_ms: u64) -> String {
    let days = unix_ms / DAY_MS;
    let mut remaining = i64::try_from(days).unwrap_or(i64::MAX);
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

    fn add_rollup(&mut self, row: &UsageRollupRow) {
        self.set_provider(&row.provider);
        self.requests = self.requests.saturating_add(row.requests);
        self.incomplete_requests = self
            .incomplete_requests
            .saturating_add(row.incomplete_requests);
        self.failed_requests = self.failed_requests.saturating_add(row.failed_requests);
        self.input_tokens = self.input_tokens.saturating_add(row.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(row.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(row.reasoning_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(row.cache_read_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(row.cache_write_tokens);
        self.cost_micro_usd = self.cost_micro_usd.saturating_add(row.cost_micro_usd);
        self.allowance = self.allowance.saturating_add(row.allowance);
        self.first_byte_ms_sum = self.first_byte_ms_sum.saturating_add(row.first_byte_ms_sum);
        self.first_byte_count = self.first_byte_count.saturating_add(row.first_byte_count);
        self.total_ms_sum = self.total_ms_sum.saturating_add(row.total_ms_sum);
        self.gen_ms_sum = self.gen_ms_sum.saturating_add(row.gen_ms_sum);
        self.gen_output_tokens = self.gen_output_tokens.saturating_add(row.gen_output_tokens);
        self.cost_known_requests = self
            .cost_known_requests
            .saturating_add(row.cost_known_requests);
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

fn group_key(record: &UsageRecord, group: UsageGroup) -> String {
    match group {
        UsageGroup::User => record.attribution().user_id().as_str().to_owned(),
        UsageGroup::Model => record.model().unwrap_or_default().to_owned(),
        UsageGroup::Protocol => codec::encode_protocol(record.protocol()).to_owned(),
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

fn rollup_group_key(row: &UsageRollupRow, group: UsageGroup) -> String {
    match group {
        UsageGroup::User => row.user_id.clone(),
        UsageGroup::Model => row.model.clone(),
        UsageGroup::Protocol => row.protocol.clone(),
        UsageGroup::Day => row.utc_day.clone(),
        UsageGroup::DownstreamKey => row.downstream_key_id.clone(),
        UsageGroup::DayModel => format!("{}|{}", row.utc_day, row.model),
        UsageGroup::Provider => row.provider.clone(),
        UsageGroup::ModelProvider => {
            let model_part = if row.model.is_empty() {
                "—"
            } else {
                row.model.as_str()
            };
            format!("{model_part}|{}", row.provider)
        }
    }
}

pub(crate) fn aggregate(
    records: &[UsageRecord],
    rollups: &[UsageRollupRow],
    group: UsageGroup,
) -> Vec<UsageAggregate> {
    let mut groups: BTreeMap<String, Accumulator> = BTreeMap::new();
    for record in records {
        groups
            .entry(group_key(record, group))
            .or_default()
            .add(record);
    }
    for row in rollups {
        groups
            .entry(rollup_group_key(row, group))
            .or_default()
            .add_rollup(row);
    }
    groups
        .into_iter()
        .map(|(group, accumulator)| accumulator.into_row(group))
        .collect()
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
