//! One additive usage rollup delta.

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_metering::UsageCounters;
use ocp_pipeline_core::ProtocolFamily;

use crate::{DEFAULT_PROVIDER, RollupKeyRef, protocol_key};

/// One pre-aggregated usage rollup delta keyed by `(utc_day, user_id, downstream_key_id, provider, model, protocol)`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageRollupDelta {
    utc_day: String,
    user_id: UserId,
    downstream_key_id: DownstreamKeyId,
    provider: String,
    model: Option<String>,
    protocol: ProtocolFamily,
    counters: UsageCounters,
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
            counters: UsageCounters {
                requests,
                input_tokens,
                output_tokens,
                reasoning_tokens,
                cache_read_tokens,
                cache_write_tokens,
                cost_micro_usd,
                allowance,
                ..UsageCounters::default()
            },
        }
    }

    /// Creates one usage rollup delta from summed counters.
    pub fn from_counters(
        utc_day: String,
        user_id: UserId,
        downstream_key_id: DownstreamKeyId,
        provider: String,
        model: Option<String>,
        protocol: ProtocolFamily,
        counters: UsageCounters,
    ) -> Self {
        Self {
            utc_day,
            user_id,
            downstream_key_id,
            provider,
            model,
            protocol,
            counters,
        }
    }

    /// Sets the upstream provider id.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }
    /// Sets the incomplete request count.
    pub fn with_incomplete_requests(mut self, incomplete_requests: u64) -> Self {
        self.counters.incomplete_requests = incomplete_requests;
        self
    }
    /// Sets the failed request count.
    pub fn with_failed_requests(mut self, failed_requests: u64) -> Self {
        self.counters.failed_requests = failed_requests;
        self
    }
    /// Sets summed first-byte latency in milliseconds.
    pub fn with_first_byte_ms_sum(mut self, first_byte_ms_sum: u64) -> Self {
        self.counters.first_byte_ms_sum = first_byte_ms_sum;
        self
    }
    /// Sets the count of requests with observed first-byte latency.
    pub fn with_first_byte_count(mut self, first_byte_count: u64) -> Self {
        self.counters.first_byte_count = first_byte_count;
        self
    }
    /// Sets summed total latency in milliseconds.
    pub fn with_total_ms_sum(mut self, total_ms_sum: u64) -> Self {
        self.counters.total_ms_sum = total_ms_sum;
        self
    }
    /// Sets summed generation duration in milliseconds.
    pub fn with_gen_ms_sum(mut self, gen_ms_sum: u64) -> Self {
        self.counters.gen_ms_sum = gen_ms_sum;
        self
    }
    /// Sets summed output tokens for requests with generation duration.
    pub fn with_gen_output_tokens(mut self, gen_output_tokens: u64) -> Self {
        self.counters.gen_output_tokens = gen_output_tokens;
        self
    }
    /// Sets the count of requests with known cost.
    pub fn with_cost_known_requests(mut self, cost_known_requests: u64) -> Self {
        self.counters.cost_known_requests = cost_known_requests;
        self
    }

    /// Returns the identity of the stored rollup row this delta adds to.
    pub fn key(&self) -> RollupKeyRef<'_> {
        RollupKeyRef {
            utc_day: &self.utc_day,
            user_id: self.user_id.as_str(),
            downstream_key_id: self.downstream_key_id.as_str(),
            provider: &self.provider,
            model: self.model.as_deref().unwrap_or_default(),
            protocol: protocol_key(self.protocol),
        }
    }

    /// Returns every counter of this delta.
    pub fn counters(&self) -> &UsageCounters {
        &self.counters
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
}
