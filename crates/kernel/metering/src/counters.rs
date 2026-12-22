//! Additive usage counters shared by every place that sums usage.

use crate::{UsageRecord, UsageStatus};

/// Saturating usage sums over any set of terminated exchanges.
///
/// One bucket of these backs the proxy's rollup batches, the stored rollup
/// rows, and query-time aggregation, so the three can never count differently.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct UsageCounters {
    /// Completed plus incomplete exchanges.
    pub requests: u64,
    /// Exchanges the downstream abandoned; also counted in `requests`.
    pub incomplete_requests: u64,
    /// Failed exchanges; never counted in `requests`.
    pub failed_requests: u64,
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Reasoning tokens.
    pub reasoning_tokens: u64,
    /// Cache-read tokens.
    pub cache_read_tokens: u64,
    /// Cache-write tokens.
    pub cache_write_tokens: u64,
    /// Known cost in micro-USD.
    pub cost_micro_usd: u64,
    /// Upstream allowance.
    pub allowance: u64,
    /// First-byte latency in milliseconds, over `first_byte_count` exchanges.
    pub first_byte_ms_sum: u64,
    /// Exchanges with an observed first byte.
    pub first_byte_count: u64,
    /// Total latency in milliseconds.
    pub total_ms_sum: u64,
    /// Time between the first byte and the end, in milliseconds.
    pub gen_ms_sum: u64,
    /// Output tokens of the exchanges behind `gen_ms_sum`.
    pub gen_output_tokens: u64,
    /// Exchanges whose cost was known.
    pub cost_known_requests: u64,
}

impl UsageCounters {
    /// Adds one record.
    ///
    /// Failed exchanges still contribute the usage they reported — tokens,
    /// cost, and allowance were consumed upstream — but never the request
    /// count (`docs/specs/core/04-metering.md`).
    pub fn record(&mut self, record: &UsageRecord) {
        let mut one = Self {
            input_tokens: record.input_tokens().unwrap_or(0),
            output_tokens: record.output_tokens().unwrap_or(0),
            reasoning_tokens: record.reasoning_tokens().unwrap_or(0),
            cache_read_tokens: record.cache_read_tokens().unwrap_or(0),
            cache_write_tokens: record.cache_write_tokens().unwrap_or(0),
            allowance: record.allowance().unwrap_or(0),
            total_ms_sum: record.total_ms(),
            ..Self::default()
        };
        match record.status() {
            UsageStatus::Completed => one.requests = 1,
            UsageStatus::Incomplete => {
                one.requests = 1;
                one.incomplete_requests = 1;
            }
            UsageStatus::Failed => one.failed_requests = 1,
        }
        if let Some(cost) = record.cost() {
            one.cost_micro_usd = cost.value();
            one.cost_known_requests = 1;
        }
        if let Some(first_byte_ms) = record.first_byte_ms() {
            one.first_byte_ms_sum = first_byte_ms;
            one.first_byte_count = 1;
            if record.total_ms() > first_byte_ms {
                one.gen_ms_sum = record.total_ms() - first_byte_ms;
                one.gen_output_tokens = one.output_tokens;
            }
        }
        self.merge(&one);
    }

    /// Adds another set of counters, saturating.
    pub fn merge(&mut self, other: &Self) {
        // Destructuring makes a counter added later a compile error here.
        let Self {
            requests,
            incomplete_requests,
            failed_requests,
            input_tokens,
            output_tokens,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_micro_usd,
            allowance,
            first_byte_ms_sum,
            first_byte_count,
            total_ms_sum,
            gen_ms_sum,
            gen_output_tokens,
            cost_known_requests,
        } = other;
        for (total, amount) in [
            (&mut self.requests, requests),
            (&mut self.incomplete_requests, incomplete_requests),
            (&mut self.failed_requests, failed_requests),
            (&mut self.input_tokens, input_tokens),
            (&mut self.output_tokens, output_tokens),
            (&mut self.reasoning_tokens, reasoning_tokens),
            (&mut self.cache_read_tokens, cache_read_tokens),
            (&mut self.cache_write_tokens, cache_write_tokens),
            (&mut self.cost_micro_usd, cost_micro_usd),
            (&mut self.allowance, allowance),
            (&mut self.first_byte_ms_sum, first_byte_ms_sum),
            (&mut self.first_byte_count, first_byte_count),
            (&mut self.total_ms_sum, total_ms_sum),
            (&mut self.gen_ms_sum, gen_ms_sum),
            (&mut self.gen_output_tokens, gen_output_tokens),
            (&mut self.cost_known_requests, cost_known_requests),
        ] {
            *total = total.saturating_add(*amount);
        }
    }
}

#[cfg(test)]
mod tests;
