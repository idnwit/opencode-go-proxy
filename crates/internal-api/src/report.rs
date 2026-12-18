//! Wire types for `POST /proxy/usage/report`: the proxy submits exactly
//! one append-only usage record per inference request at stream end; the
//! console service deduplicates by record id. The record mirrors the kernel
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

fn default_provider() -> String {
    "opencode-go".to_owned()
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

/// Request of `POST /proxy/usage/report`: exactly one usage record.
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

/// Response of `POST /proxy/usage/report`.
///
/// Empty in v1: delivery is at-least-once and the proxy stops retrying on any
/// success response, whether the record was new or a duplicate. The empty
/// object keeps the response additive for future fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageReportResponse {}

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

/// Request of `POST /proxy/usage/rollup`: a batch of pre-aggregated usage rollup deltas.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageRollupRequest {
    batch_id: String,
    entries: Vec<UsageRollupEntryWire>,
}

impl UsageRollupRequest {
    /// Creates a rollup request carrying one batch id and its rollup entries.
    pub fn new(batch_id: String, entries: Vec<UsageRollupEntryWire>) -> Self {
        Self { batch_id, entries }
    }

    /// Returns the idempotency batch id.
    pub fn batch_id(&self) -> &str {
        &self.batch_id
    }

    /// Returns the rollup entries in this batch.
    pub fn entries(&self) -> &[UsageRollupEntryWire] {
        &self.entries
    }

    /// Consumes the request and returns the batch id and rollup entries.
    pub fn into_parts(self) -> (String, Vec<UsageRollupEntryWire>) {
        (self.batch_id, self.entries)
    }
}

/// Response of `POST /proxy/usage/rollup`.
///
/// Empty in v1: delivery is at-least-once and the proxy stops retrying on any
/// success response, whether the batch was new or a duplicate. The empty
/// object keeps the response additive for future fields.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct UsageRollupResponse {}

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
        for field in [
            "model",
            "input_tokens",
            "cost_micro_usd",
            "first_byte_ms",
            "request_body",
            "response_body",
        ] {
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

    #[test]
    fn usage_record_request_body_round_trip() {
        let record = sample_record()
            .with_request_body(Some(r#"{"model":"gpt-5"}"#.to_owned()))
            .with_response_body(Some(r#"{"id":"resp-1"}"#.to_owned()));
        assert_eq!(record.request_body(), Some(r#"{"model":"gpt-5"}"#));
        assert_eq!(record.response_body(), Some(r#"{"id":"resp-1"}"#));
        let json = serde_json::to_string(&record).unwrap();
        let back: UsageRecordWire = serde_json::from_str(&json).unwrap();
        assert_eq!(back, record);
    }

    #[test]
    fn usage_rollup_round_trip_and_empty_response() {
        let entry = UsageRollupEntryWire::new(
            "2026-12-17".to_owned(),
            "user-1".to_owned(),
            "dk-1".to_owned(),
            Some("gpt-5".to_owned()),
            ProtocolWire::Responses,
            5,
            4,
            100,
            200,
            10,
            20,
            30,
            450,
            2,
        )
        .with_provider("opencode-go")
        .with_extended_metrics(1, 1, 300, 4, 2400, 1800, 190, 3);
        let req = UsageRollupRequest::new("batch-1".to_owned(), vec![entry.clone()]);
        let json = serde_json::to_string(&req).unwrap();
        let back: UsageRollupRequest = serde_json::from_str(&json).unwrap();
        assert_eq!(back, req);
        assert_eq!(back.batch_id(), "batch-1");
        assert_eq!(back.entries(), &[entry]);
        assert_eq!(back.entries()[0].provider(), "opencode-go");
        assert_eq!(back.entries()[0].incomplete_requests(), 1);
        assert_eq!(back.entries()[0].failed_requests(), 1);
        assert_eq!(back.entries()[0].first_byte_ms_sum(), 300);
        assert_eq!(back.entries()[0].first_byte_count(), 4);
        assert_eq!(back.entries()[0].total_ms_sum(), 2400);
        assert_eq!(back.entries()[0].gen_ms_sum(), 1800);
        assert_eq!(back.entries()[0].gen_output_tokens(), 190);
        assert_eq!(back.entries()[0].cost_known_requests(), 3);

        let resp_json = serde_json::to_string(&UsageRollupResponse::default()).unwrap();
        assert_eq!(resp_json, "{}");
        let parsed_resp: UsageRollupResponse = serde_json::from_str(r#"{"future":1}"#).unwrap();
        assert_eq!(parsed_resp, UsageRollupResponse::default());
    }

    #[test]
    fn provider_defaults_when_omitted_and_round_trips() {
        let mut record_val = serde_json::to_value(sample_record()).unwrap();
        record_val.as_object_mut().unwrap().remove("provider");
        let parsed_record: UsageRecordWire = serde_json::from_value(record_val).unwrap();
        assert_eq!(parsed_record.provider(), "opencode-go");

        let custom = sample_record().with_provider("zen");
        assert_eq!(custom.provider(), "zen");
        let json = serde_json::to_string(&custom).unwrap();
        let back: UsageRecordWire = serde_json::from_str(&json).unwrap();
        assert_eq!(back.provider(), "zen");
    }
}
