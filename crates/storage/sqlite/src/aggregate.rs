use std::collections::BTreeMap;

use ocp_kernel_metering::{UsageRecord, UsageStatus};
use ocp_storage_contract::{UsageAggregate, UsageGroup};

use crate::codec;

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
    requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cost_micro_usd: u64,
    allowance: u64,
}

impl Accumulator {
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
            .saturating_add(record.cost().map_or(0, |cost| cost.value()));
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

fn group_key(record: &UsageRecord, group: UsageGroup) -> String {
    match group {
        UsageGroup::User => record.attribution().user_id().as_str().to_owned(),
        UsageGroup::Model => record.model().unwrap_or_default().to_owned(),
        UsageGroup::Protocol => codec::encode_protocol(record.protocol()).to_owned(),
        UsageGroup::Day => utc_day_key(record.timestamp_unix_ms()),
    }
}

pub(crate) fn aggregate(records: &[UsageRecord], group: UsageGroup) -> Vec<UsageAggregate> {
    let mut groups: BTreeMap<String, Accumulator> = BTreeMap::new();
    for record in records {
        groups
            .entry(group_key(record, group))
            .or_default()
            .add(record);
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
