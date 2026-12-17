#![doc = include_str!("../README.md")]

mod cost;
mod record;
#[cfg(test)]
mod tests;

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_pipeline_core::ProtocolFamily;

pub use cost::normalize_cost;
pub use record::record_from_observation;

/// Integer micro-USD; floating point never enters metering or quota paths.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MicroUsd {
    value: u64,
}

impl MicroUsd {
    /// Creates a micro-USD amount.
    pub fn new(value: u64) -> Self {
        Self { value }
    }

    /// Returns the integer micro-USD amount.
    pub fn value(&self) -> u64 {
        self.value
    }
}

/// Opaque append-only usage record identifier.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct UsageRecordId {
    value: String,
}

impl UsageRecordId {
    /// Creates an opaque usage record id.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// Returns the opaque id.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

/// Completion state of one metered response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageStatus {
    /// The upstream response completed.
    Completed,
    /// The stream ended before terminal usage or completion was observed.
    Incomplete,
    /// The upstream exchange failed.
    Failed,
}

/// Request timing measured by the proxy clock.
pub struct RequestTiming {
    started_at_unix_ms: u64,
    first_byte_ms: Option<u64>,
    total_ms: u64,
}

impl RequestTiming {
    /// Creates request timing relative to request start.
    pub fn new(started_at_unix_ms: u64, first_byte_ms: Option<u64>, total_ms: u64) -> Self {
        Self {
            started_at_unix_ms,
            first_byte_ms,
            total_ms,
        }
    }

    /// Returns request start as a UTC Unix timestamp in milliseconds.
    pub fn started_at_unix_ms(&self) -> u64 {
        self.started_at_unix_ms
    }
    /// Returns first-byte latency when observed.
    pub fn first_byte_ms(&self) -> Option<u64> {
        self.first_byte_ms
    }
    /// Returns total latency.
    pub fn total_ms(&self) -> u64 {
        self.total_ms
    }
}

/// Attribution facts that never contain key material.
pub struct Attribution {
    user_id: UserId,
    downstream_key_id: DownstreamKeyId,
    upstream_key_id: KeyId,
    session_id: SessionId,
    provider: String,
}

impl Attribution {
    /// Creates record attribution with the default `"opencode-go"` provider.
    pub fn new(
        user_id: UserId,
        downstream_key_id: DownstreamKeyId,
        upstream_key_id: KeyId,
        session_id: SessionId,
    ) -> Self {
        Self {
            user_id,
            downstream_key_id,
            upstream_key_id,
            session_id,
            provider: "opencode-go".to_owned(),
        }
    }

    /// Sets the upstream provider identifier.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }

    /// Returns the internal member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    /// Returns the downstream key id.
    pub fn downstream_key_id(&self) -> &DownstreamKeyId {
        &self.downstream_key_id
    }
    /// Returns the opaque upstream key id.
    pub fn upstream_key_id(&self) -> &KeyId {
        &self.upstream_key_id
    }
    /// Returns the upstream session id.
    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }
    /// Returns the upstream provider identifier.
    pub fn provider(&self) -> &str {
        &self.provider
    }
}

/// The append-only usage record schema; it never carries prompt or completion content.
pub struct UsageRecord {
    id: UsageRecordId,
    timestamp_unix_ms: u64,
    attribution: Attribution,
    protocol: ProtocolFamily,
    model: Option<String>,
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    cost: Option<MicroUsd>,
    billing_source: Option<String>,
    allowance: Option<u64>,
    status: UsageStatus,
    first_byte_ms: Option<u64>,
    total_ms: u64,
}

impl UsageRecord {
    /// Reconstructs one record from parts already validated at a boundary.
    ///
    /// The console service uses this to map the wire report schema back into
    /// the kernel record before persistence; every optional field stays
    /// exactly as observed, absent fields stay absent.
    // Allow reason: the constructor mirrors the flat record schema; every
    // field is required data of one record and grouping them would invent
    // structure the schema does not have.
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        id: UsageRecordId,
        timestamp_unix_ms: u64,
        attribution: Attribution,
        protocol: ProtocolFamily,
        model: Option<String>,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        reasoning_tokens: Option<u64>,
        cache_read_tokens: Option<u64>,
        cache_write_tokens: Option<u64>,
        cost: Option<MicroUsd>,
        billing_source: Option<String>,
        allowance: Option<u64>,
        status: UsageStatus,
        first_byte_ms: Option<u64>,
        total_ms: u64,
    ) -> Self {
        Self {
            id,
            timestamp_unix_ms,
            attribution,
            protocol,
            model,
            input_tokens,
            output_tokens,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost,
            billing_source,
            allowance,
            status,
            first_byte_ms,
            total_ms,
        }
    }

    /// Sets the upstream provider identifier on the record attribution.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.attribution = self.attribution.with_provider(provider);
        self
    }

    /// Returns the record id.
    pub fn id(&self) -> &UsageRecordId {
        &self.id
    }
    /// Returns request-start time as a UTC Unix timestamp in milliseconds.
    pub fn timestamp_unix_ms(&self) -> u64 {
        self.timestamp_unix_ms
    }
    /// Returns record attribution.
    pub fn attribution(&self) -> &Attribution {
        &self.attribution
    }
    /// Returns the upstream provider identifier.
    pub fn provider(&self) -> &str {
        self.attribution.provider()
    }
    /// Returns the endpoint protocol family.
    pub fn protocol(&self) -> ProtocolFamily {
        self.protocol
    }
    /// Returns the exact requested model id.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
    /// Returns input tokens.
    pub fn input_tokens(&self) -> Option<u64> {
        self.input_tokens
    }
    /// Returns output tokens.
    pub fn output_tokens(&self) -> Option<u64> {
        self.output_tokens
    }
    /// Returns reasoning tokens.
    pub fn reasoning_tokens(&self) -> Option<u64> {
        self.reasoning_tokens
    }
    /// Returns cache-read tokens.
    pub fn cache_read_tokens(&self) -> Option<u64> {
        self.cache_read_tokens
    }
    /// Returns cache-write tokens.
    pub fn cache_write_tokens(&self) -> Option<u64> {
        self.cache_write_tokens
    }
    /// Returns normalized integer micro-USD cost.
    pub fn cost(&self) -> Option<MicroUsd> {
        self.cost
    }
    /// Returns the upstream billing source.
    pub fn billing_source(&self) -> Option<&str> {
        self.billing_source.as_deref()
    }
    /// Returns upstream allowance consumption.
    pub fn allowance(&self) -> Option<u64> {
        self.allowance
    }
    /// Returns completion status.
    pub fn status(&self) -> UsageStatus {
        self.status
    }
    /// Returns first-byte latency.
    pub fn first_byte_ms(&self) -> Option<u64> {
        self.first_byte_ms
    }
    /// Returns total latency.
    pub fn total_ms(&self) -> u64 {
        self.total_ms
    }
}

/// Metering validation and normalization failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MeteringError {
    /// The upstream cost decimal is negative, malformed, or overflows micro-USD.
    InvalidCost,
    /// A required attribution or usage field is absent.
    MissingField,
}

impl MeteringError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidCost => "invalid_usage_cost",
            Self::MissingField => "missing_usage_field",
        }
    }
}

impl std::fmt::Display for MeteringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidCost => {
                f.write_str("upstream cost decimal is negative, malformed, or overflows micro-USD")
            }
            Self::MissingField => f.write_str("a required attribution or usage field is absent"),
        }
    }
}

impl std::error::Error for MeteringError {}
