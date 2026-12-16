//! Wire types for `POST /internal/usage/report`: the proxy submits exactly
//! one append-only usage record per inference request at stream end; the
//! account service deduplicates by record id. The record mirrors the kernel
//! usage record schema of `docs/specs/core/04-metering.md` in wire form.

use serde::{Deserialize, Serialize};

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
        }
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
}

/// Request of `POST /internal/usage/report`: exactly one usage record.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageReportRequest {
    record: UsageRecordWire,
}

impl UsageReportRequest {
    /// Creates a report request carrying one usage record.
    pub fn new(record: UsageRecordWire) -> Self {
        Self { record }
    }

    /// Returns the usage record.
    pub fn record(&self) -> &UsageRecordWire {
        &self.record
    }

    /// Consumes the request and returns the usage record.
    pub fn into_record(self) -> UsageRecordWire {
        self.record
    }
}

/// Response of `POST /internal/usage/report`.
///
/// Empty in v1: delivery is at-least-once and the proxy stops retrying on any
/// success response, whether the record was new or a duplicate. The empty
/// object keeps the response additive for future fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageReportResponse {}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_record() -> UsageRecordWire {
        UsageRecordWire::new(
            "rec-1".to_owned(),
            1_700_000_000_000,
            "user-1".to_owned(),
            "dk-1".to_owned(),
            "uk-1".to_owned(),
            "sess-1".to_owned(),
            ProtocolWire::ChatCompletions,
            UsageStatusWire::Completed,
            1240,
        )
        .with_model(Some("gpt-5".to_owned()))
        .with_tokens(Some(10), Some(20), None, Some(3), None)
        .with_cost_micro_usd(Some(42))
        .with_billing_source(Some("subscription".to_owned()))
        .with_allowance(Some(1))
        .with_first_byte_ms(Some(120))
    }

    #[test]
    fn usage_record_round_trip() {
        let record = sample_record();
        let json = serde_json::to_string(&record).unwrap();
        let back: UsageRecordWire = serde_json::from_str(&json).unwrap();
        assert_eq!(back, record, "case=round-trip");
    }

    #[test]
    fn protocol_uses_spec_wire_keys() {
        let cases = [
            (ProtocolWire::Messages, "messages"),
            (ProtocolWire::Responses, "responses"),
            (ProtocolWire::ChatCompletions, "chat-completions"),
        ];
        for (protocol, want) in cases {
            let json = serde_json::to_string(&protocol).unwrap();
            assert_eq!(json, format!("\"{want}\""), "case={want}");
        }
    }

    #[test]
    fn absent_observation_fields_stay_absent() {
        let record = UsageRecordWire::new(
            "rec-2".to_owned(),
            1,
            "user-1".to_owned(),
            "dk-1".to_owned(),
            "uk-1".to_owned(),
            "sess-1".to_owned(),
            ProtocolWire::Messages,
            UsageStatusWire::Failed,
            5,
        );
        let json = serde_json::to_string(&record).unwrap();
        for field in ["model", "input_tokens", "cost_micro_usd", "first_byte_ms"] {
            assert!(!json.contains(field), "case={field} json={json}");
        }
    }

    #[test]
    fn status_uses_spec_wire_keys() {
        let cases = [
            (UsageStatusWire::Completed, "completed"),
            (UsageStatusWire::Incomplete, "incomplete"),
            (UsageStatusWire::Failed, "failed"),
        ];
        for (status, want) in cases {
            let json = serde_json::to_string(&status).unwrap();
            assert_eq!(json, format!("\"{want}\""), "case={want}");
        }
    }

    #[test]
    fn report_request_round_trip() {
        let request = UsageReportRequest::new(sample_record());
        let json = serde_json::to_string(&request).unwrap();
        let back: UsageReportRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, request, "case=request-round-trip");
    }

    #[test]
    fn empty_response_round_trip_and_additive() {
        let json = serde_json::to_string(&UsageReportResponse::default()).unwrap();
        assert_eq!(json, "{}", "case=empty-object");
        let parsed: UsageReportResponse = serde_json::from_str(r#"{"future":true}"#).unwrap();
        assert_eq!(parsed, UsageReportResponse::default(), "case=additive");
    }

    #[test]
    fn record_tolerates_unknown_fields() {
        let mut value = serde_json::to_value(sample_record()).unwrap();
        value["future_field"] = serde_json::json!("x");
        let parsed: UsageRecordWire = serde_json::from_value(value).unwrap();
        assert_eq!(parsed, sample_record(), "case=additive");
    }
}
