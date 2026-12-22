//! One append-only usage record in wire form.

use serde::{Deserialize, Serialize};

use super::default_provider;

/// The endpoint protocol family, with the wire keys of the metering spec.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProtocolWire {
    /// Anthropic Messages traffic.
    Messages,
    /// OpenAI Responses traffic.
    Responses,
    /// OpenAI Chat Completions traffic.
    ChatCompletions,
}

/// Completion state of one metered response.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageStatusWire {
    /// The upstream response completed.
    Completed,
    /// The stream ended before terminal usage or completion was observed.
    Incomplete,
    /// The upstream exchange failed.
    Failed,
}

/// One append-only usage record in wire form.
///
/// Required fields are constructor parameters; observed-but-absent fields are
/// attached with `with_*` builders, mirroring the rule that incomplete and
/// failed exchanges still record whatever was observed. Records never contain
/// prompt or completion content.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageRecordWire {
    id: String,
    timestamp_unix_ms: u64,
    user_id: String,
    downstream_key_id: String,
    upstream_key_id: String,
    session_id: String,
    #[serde(default = "default_provider")]
    provider: String,
    protocol: ProtocolWire,
    status: UsageStatusWire,
    total_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_read_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_write_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost_micro_usd: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    billing_source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    allowance: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    first_byte_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    request_body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response_body: Option<String>,
}

impl UsageRecordWire {
    /// Creates a record with the fields every report carries.
    // Allow reason: the constructor mirrors the flat wire schema; every field
    // is required data of one record and grouping them would invent structure
    // the wire does not have.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        timestamp_unix_ms: u64,
        user_id: String,
        downstream_key_id: String,
        upstream_key_id: String,
        session_id: String,
        protocol: ProtocolWire,
        status: UsageStatusWire,
        total_ms: u64,
    ) -> Self {
        Self {
            id,
            timestamp_unix_ms,
            user_id,
            downstream_key_id,
            upstream_key_id,
            session_id,
            provider: default_provider(),
            protocol,
            status,
            total_ms,
            model: None,
            input_tokens: None,
            output_tokens: None,
            reasoning_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            cost_micro_usd: None,
            billing_source: None,
            allowance: None,
            first_byte_ms: None,
            request_body: None,
            response_body: None,
        }
    }

    /// Sets the upstream provider identifier.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }

    /// Attaches the exact requested model id.
    pub fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }

    /// Attaches observed token usage.
    pub fn with_tokens(
        mut self,
        input: Option<u64>,
        output: Option<u64>,
        reasoning: Option<u64>,
        cache_read: Option<u64>,
        cache_write: Option<u64>,
    ) -> Self {
        self.input_tokens = input;
        self.output_tokens = output;
        self.reasoning_tokens = reasoning;
        self.cache_read_tokens = cache_read;
        self.cache_write_tokens = cache_write;
        self
    }

    /// Attaches normalized integer micro-USD cost.
    pub fn with_cost_micro_usd(mut self, cost: Option<u64>) -> Self {
        self.cost_micro_usd = cost;
        self
    }

    /// Attaches the upstream billing source.
    pub fn with_billing_source(mut self, source: Option<String>) -> Self {
        self.billing_source = source;
        self
    }

    /// Attaches upstream allowance consumption.
    pub fn with_allowance(mut self, allowance: Option<u64>) -> Self {
        self.allowance = allowance;
        self
    }

    /// Attaches first-byte latency when observed.
    pub fn with_first_byte_ms(mut self, first_byte_ms: Option<u64>) -> Self {
        self.first_byte_ms = first_byte_ms;
        self
    }

    /// Attaches the captured request body when trace mode is enabled.
    pub fn with_request_body(mut self, body: Option<String>) -> Self {
        self.request_body = body;
        self
    }

    /// Attaches the captured response body when trace mode is enabled.
    pub fn with_response_body(mut self, body: Option<String>) -> Self {
        self.response_body = body;
        self
    }

    /// Returns the record id, unique across proxy restarts.
    pub fn id(&self) -> &str {
        &self.id
    }
    /// Returns request-start time as a UTC Unix timestamp in milliseconds.
    pub fn timestamp_unix_ms(&self) -> u64 {
        self.timestamp_unix_ms
    }
    /// Returns the internal member id.
    pub fn user_id(&self) -> &str {
        &self.user_id
    }
    /// Returns the downstream key id.
    pub fn downstream_key_id(&self) -> &str {
        &self.downstream_key_id
    }
    /// Returns the opaque upstream key id; never key material.
    pub fn upstream_key_id(&self) -> &str {
        &self.upstream_key_id
    }
    /// Returns the upstream session id.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }
    /// Returns the upstream provider identifier.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns the endpoint protocol family.
    pub fn protocol(&self) -> ProtocolWire {
        self.protocol
    }
    /// Returns the completion status.
    pub fn status(&self) -> UsageStatusWire {
        self.status
    }
    /// Returns total latency.
    pub fn total_ms(&self) -> u64 {
        self.total_ms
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
    pub fn cost_micro_usd(&self) -> Option<u64> {
        self.cost_micro_usd
    }
    /// Returns the upstream billing source.
    pub fn billing_source(&self) -> Option<&str> {
        self.billing_source.as_deref()
    }
    /// Returns upstream allowance consumption.
    pub fn allowance(&self) -> Option<u64> {
        self.allowance
    }
    /// Returns first-byte latency when observed.
    pub fn first_byte_ms(&self) -> Option<u64> {
        self.first_byte_ms
    }
    /// Returns the captured request body when trace mode is enabled.
    pub fn request_body(&self) -> Option<&str> {
        self.request_body.as_deref()
    }
    /// Returns the captured response body when trace mode is enabled.
    pub fn response_body(&self) -> Option<&str> {
        self.response_body.as_deref()
    }
}
