//! One aggregated usage row.

use ocp_kernel_metering::UsageCounters;

use crate::DEFAULT_PROVIDER;

/// One usage aggregate row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageAggregate {
    group: String,
    provider: String,
    counters: UsageCounters,
}

impl UsageAggregate {
    /// Creates one aggregate row with default provider and zeroed Phase 2 metrics.
    pub fn new(
        group: String,
        requests: u64,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cost_micro_usd: u64,
        allowance: u64,
    ) -> Self {
        Self {
            group,
            provider: DEFAULT_PROVIDER.to_owned(),
            counters: UsageCounters {
                requests,
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cost_micro_usd,
                allowance,
                ..UsageCounters::default()
            },
        }
    }

    /// Creates one aggregate row from summed counters.
    pub(crate) fn from_counters(group: String, provider: String, counters: UsageCounters) -> Self {
        Self {
            group,
            provider,
            counters,
        }
    }

    /// Returns the group key.
    pub fn group(&self) -> &str {
        &self.group
    }
    /// Returns the upstream provider id.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns request count.
    pub fn requests(&self) -> u64 {
        self.counters.requests
    }
    /// Returns incomplete request count.
    pub fn incomplete_requests(&self) -> u64 {
        self.counters.incomplete_requests
    }
    /// Returns failed request count.
    pub fn failed_requests(&self) -> u64 {
        self.counters.failed_requests
    }
    /// Returns summed input tokens.
    pub fn input_tokens(&self) -> u64 {
        self.counters.input_tokens
    }
    /// Returns summed output tokens.
    pub fn output_tokens(&self) -> u64 {
        self.counters.output_tokens
    }
    /// Returns summed reasoning tokens.
    pub fn reasoning_tokens(&self) -> u64 {
        self.counters.reasoning_tokens
    }
    /// Returns summed cache-read tokens.
    pub fn cache_read_tokens(&self) -> u64 {
        self.counters.cache_read_tokens
    }
    /// Returns summed cache-write tokens.
    pub fn cache_write_tokens(&self) -> u64 {
        self.counters.cache_write_tokens
    }
    /// Returns summed micro-USD cost.
    pub fn cost_micro_usd(&self) -> u64 {
        self.counters.cost_micro_usd
    }
    /// Returns summed upstream allowance.
    pub fn allowance(&self) -> u64 {
        self.counters.allowance
    }
    /// Returns summed first-byte latency in milliseconds.
    pub fn first_byte_ms_sum(&self) -> u64 {
        self.counters.first_byte_ms_sum
    }
    /// Returns the count of requests with observed first-byte latency.
    pub fn first_byte_count(&self) -> u64 {
        self.counters.first_byte_count
    }
    /// Returns summed total latency in milliseconds.
    pub fn total_ms_sum(&self) -> u64 {
        self.counters.total_ms_sum
    }
    /// Returns summed generation duration in milliseconds.
    pub fn gen_ms_sum(&self) -> u64 {
        self.counters.gen_ms_sum
    }
    /// Returns summed output tokens for requests with generation duration.
    pub fn gen_output_tokens(&self) -> u64 {
        self.counters.gen_output_tokens
    }
    /// Returns the count of requests with known cost.
    pub fn cost_known_requests(&self) -> u64 {
        self.counters.cost_known_requests
    }
}
