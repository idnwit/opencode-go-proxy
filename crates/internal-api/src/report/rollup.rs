//! Pre-aggregated usage rollup entry in wire form.

use serde::{Deserialize, Serialize};

use super::default_provider;
use super::record::ProtocolWire;

/// One pre-aggregated usage rollup delta in wire form for `POST /proxy/usage/rollup`.
///
/// Keyed by `(utc_day, user_id, downstream_key_id, model, protocol, provider)`.
/// `completed_or_incomplete` counts completed and incomplete requests only,
/// while token, cost, and allowance totals sum all statuses including failed.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageRollupEntryWire {
    utc_day: String,
    user_id: String,
    downstream_key_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    protocol: ProtocolWire,
    #[serde(default = "default_provider")]
    provider: String,
    requests: u64,
    completed_or_incomplete: u64,
    #[serde(default)]
    incomplete_requests: u64,
    #[serde(default)]
    failed_requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    cost_micro_usd: u64,
    allowance: u64,
    #[serde(default)]
    first_byte_ms_sum: u64,
    #[serde(default)]
    first_byte_count: u64,
    #[serde(default)]
    total_ms_sum: u64,
    #[serde(default)]
    gen_ms_sum: u64,
    #[serde(default)]
    gen_output_tokens: u64,
    #[serde(default)]
    cost_known_requests: u64,
}

impl UsageRollupEntryWire {
    /// Creates one rollup delta entry.
    // Allow reason: mirrors the flat rollup wire schema without inventing extra wrapper structs.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        utc_day: String,
        user_id: String,
        downstream_key_id: String,
        model: Option<String>,
        protocol: ProtocolWire,
        requests: u64,
        completed_or_incomplete: u64,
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
            model,
            protocol,
            provider: default_provider(),
            requests,
            completed_or_incomplete,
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

    /// Sets the upstream provider identifier.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }

    /// Attaches status breakdown, latency, generation throughput, and cost-coverage counters.
    #[allow(clippy::too_many_arguments)]
    pub fn with_extended_metrics(
        mut self,
        incomplete_requests: u64,
        failed_requests: u64,
        first_byte_ms_sum: u64,
        first_byte_count: u64,
        total_ms_sum: u64,
        gen_ms_sum: u64,
        gen_output_tokens: u64,
        cost_known_requests: u64,
    ) -> Self {
        self.incomplete_requests = incomplete_requests;
        self.failed_requests = failed_requests;
        self.first_byte_ms_sum = first_byte_ms_sum;
        self.first_byte_count = first_byte_count;
        self.total_ms_sum = total_ms_sum;
        self.gen_ms_sum = gen_ms_sum;
        self.gen_output_tokens = gen_output_tokens;
        self.cost_known_requests = cost_known_requests;
        self
    }

    /// Returns the UTC day formatted as `YYYY-MM-DD`.
    pub fn utc_day(&self) -> &str {
        &self.utc_day
    }
    /// Returns the internal member id.
    pub fn user_id(&self) -> &str {
        &self.user_id
    }
    /// Returns the downstream key id.
    pub fn downstream_key_id(&self) -> &str {
        &self.downstream_key_id
    }
    /// Returns the exact requested model id, when present.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
    /// Returns the endpoint protocol family.
    pub fn protocol(&self) -> ProtocolWire {
        self.protocol
    }
    /// Returns the upstream provider identifier.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns total requests in this rollup bucket.
    pub fn requests(&self) -> u64 {
        self.requests
    }
    /// Returns the count of completed and incomplete requests in this bucket.
    pub fn completed_or_incomplete(&self) -> u64 {
        self.completed_or_incomplete
    }
    /// Returns the count of incomplete requests in this bucket.
    pub fn incomplete_requests(&self) -> u64 {
        self.incomplete_requests
    }
    /// Returns the count of failed requests in this bucket.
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
    /// Returns summed normalized integer micro-USD cost.
    pub fn cost_micro_usd(&self) -> u64 {
        self.cost_micro_usd
    }
    /// Returns summed upstream allowance consumption.
    pub fn allowance(&self) -> u64 {
        self.allowance
    }
    /// Returns summed first-byte latency in milliseconds.
    pub fn first_byte_ms_sum(&self) -> u64 {
        self.first_byte_ms_sum
    }
    /// Returns the count of requests with an observed first-byte latency.
    pub fn first_byte_count(&self) -> u64 {
        self.first_byte_count
    }
    /// Returns summed total request latency in milliseconds.
    pub fn total_ms_sum(&self) -> u64 {
        self.total_ms_sum
    }
    /// Returns summed generation duration (`total_ms - first_byte_ms` when positive) in milliseconds.
    pub fn gen_ms_sum(&self) -> u64 {
        self.gen_ms_sum
    }
    /// Returns summed output tokens for requests with positive generation duration.
    pub fn gen_output_tokens(&self) -> u64 {
        self.gen_output_tokens
    }
    /// Returns the count of requests with an observed cost.
    pub fn cost_known_requests(&self) -> u64 {
        self.cost_known_requests
    }
}
