//! One additive usage rollup delta.

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_pipeline_core::ProtocolFamily;

use crate::DEFAULT_PROVIDER;

/// One pre-aggregated usage rollup delta keyed by `(utc_day, user_id, downstream_key_id, provider, model, protocol)`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageRollupDelta {
    utc_day: String,
    user_id: UserId,
    downstream_key_id: DownstreamKeyId,
    provider: String,
    model: Option<String>,
    protocol: ProtocolFamily,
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

impl UsageRollupDelta {
    /// Creates one usage rollup delta with default provider and zeroed Phase 2 metrics.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        utc_day: String,
        user_id: UserId,
        downstream_key_id: DownstreamKeyId,
        model: Option<String>,
        protocol: ProtocolFamily,
        requests: u64,
        input_tokens: u64,
        output_tokens: u64,
        reasoning_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        cost_micro_usd: u64,
        allowance: u64,
    ) -> Self {
        Self {
            utc_day,
            user_id,
            downstream_key_id,
            provider: DEFAULT_PROVIDER.to_owned(),
            model,
            protocol,
            requests,
            incomplete_requests: 0,
            failed_requests: 0,
            input_tokens,
            output_tokens,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_micro_usd,
            allowance,
            first_byte_ms_sum: 0,
            first_byte_count: 0,
            total_ms_sum: 0,
            gen_ms_sum: 0,
            gen_output_tokens: 0,
            cost_known_requests: 0,
        }
    }

    /// Sets the upstream provider id.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }
    /// Sets the incomplete request count.
    pub fn with_incomplete_requests(mut self, incomplete_requests: u64) -> Self {
        self.incomplete_requests = incomplete_requests;
        self
    }
    /// Sets the failed request count.
    pub fn with_failed_requests(mut self, failed_requests: u64) -> Self {
        self.failed_requests = failed_requests;
        self
    }
    /// Sets summed first-byte latency in milliseconds.
    pub fn with_first_byte_ms_sum(mut self, first_byte_ms_sum: u64) -> Self {
        self.first_byte_ms_sum = first_byte_ms_sum;
        self
    }
    /// Sets the count of requests with observed first-byte latency.
    pub fn with_first_byte_count(mut self, first_byte_count: u64) -> Self {
        self.first_byte_count = first_byte_count;
        self
    }
    /// Sets summed total latency in milliseconds.
    pub fn with_total_ms_sum(mut self, total_ms_sum: u64) -> Self {
        self.total_ms_sum = total_ms_sum;
        self
    }
    /// Sets summed generation duration in milliseconds.
    pub fn with_gen_ms_sum(mut self, gen_ms_sum: u64) -> Self {
        self.gen_ms_sum = gen_ms_sum;
        self
    }
    /// Sets summed output tokens for requests with generation duration.
    pub fn with_gen_output_tokens(mut self, gen_output_tokens: u64) -> Self {
        self.gen_output_tokens = gen_output_tokens;
        self
    }
    /// Sets the count of requests with known cost.
    pub fn with_cost_known_requests(mut self, cost_known_requests: u64) -> Self {
        self.cost_known_requests = cost_known_requests;
        self
    }

    /// Returns the UTC calendar date formatted as `YYYY-MM-DD`.
    pub fn utc_day(&self) -> &str {
        &self.utc_day
    }
    /// Returns the internal member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    /// Returns the downstream key id.
    pub fn downstream_key_id(&self) -> &DownstreamKeyId {
        &self.downstream_key_id
    }
    /// Returns the upstream provider id.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns the exact model id when present.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
    /// Returns the endpoint protocol family.
    pub fn protocol(&self) -> ProtocolFamily {
        self.protocol
    }
    /// Returns completed + incomplete request count.
    pub fn requests(&self) -> u64 {
        self.requests
    }
    /// Returns incomplete request count.
    pub fn incomplete_requests(&self) -> u64 {
        self.incomplete_requests
    }
    /// Returns failed request count.
    pub fn failed_requests(&self) -> u64 {
        self.failed_requests
    }
    /// Returns summed input tokens.
    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }
    /// Returns summed output tokens.
    pub fn output_tokens(&self) -> u64 {
        self.output_tokens
    }
    /// Returns summed reasoning tokens.
    pub fn reasoning_tokens(&self) -> u64 {
        self.reasoning_tokens
    }
    /// Returns summed cache-read tokens.
    pub fn cache_read_tokens(&self) -> u64 {
        self.cache_read_tokens
    }
    /// Returns summed cache-write tokens.
    pub fn cache_write_tokens(&self) -> u64 {
        self.cache_write_tokens
    }
    /// Returns summed micro-USD cost.
    pub fn cost_micro_usd(&self) -> u64 {
        self.cost_micro_usd
    }
    /// Returns summed upstream allowance.
    pub fn allowance(&self) -> u64 {
        self.allowance
    }
    /// Returns summed first-byte latency in milliseconds.
    pub fn first_byte_ms_sum(&self) -> u64 {
        self.first_byte_ms_sum
    }
    /// Returns the count of requests with observed first-byte latency.
    pub fn first_byte_count(&self) -> u64 {
        self.first_byte_count
    }
    /// Returns summed total latency in milliseconds.
    pub fn total_ms_sum(&self) -> u64 {
        self.total_ms_sum
    }
    /// Returns summed generation duration in milliseconds.
    pub fn gen_ms_sum(&self) -> u64 {
        self.gen_ms_sum
    }
    /// Returns summed output tokens for requests with generation duration.
    pub fn gen_output_tokens(&self) -> u64 {
        self.gen_output_tokens
    }
    /// Returns the count of requests with known cost.
    pub fn cost_known_requests(&self) -> u64 {
        self.cost_known_requests
    }
}
