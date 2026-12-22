//! Usage-report delivery: kernel record to wire conversion and the
//! fire-and-forget sink implementing at-least-once delivery with bounded
//! retry.
//!
//! `docs/specs/core/06-account-service.md` usage-report rules 1-4: reports
//! are emitted off the response path, delivery is at-least-once (the account
//! service deduplicates by record id), and retry exhaustion drops the report
//! with a warning log — the accepted crash window of v1.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;

use ocp_edge_api::{TracePayload, UsageSink};
use ocp_internal_api::{
    ProtocolWire, UsageRecordWire, UsageReportRequest, UsageRollupEntryWire, UsageRollupRequest,
    UsageStatusWire,
};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_metering::{UsageCounters, UsageRecord, UsageStatus, utc_day_key};
use ocp_pipeline_core::ProtocolFamily;

use crate::client::InternalClient;

/// Maximum delivery attempts per usage record, including the first.
///
/// The bound keeps a dead console service from queueing unbounded work in
/// proxy memory; exhaustion drops the record per spec rule 2.
pub const REPORT_MAX_ATTEMPTS: u32 = 3;

/// Backoff between delivery attempts in milliseconds.
pub(crate) const REPORT_RETRY_BACKOFF_MS: u64 = 250;

/// Converts one kernel usage record into its wire form.
///
/// Field-for-field mirror of `docs/specs/core/04-metering.md`: observed
/// fields attach, absent fields stay absent.
pub fn to_wire(record: &UsageRecord) -> UsageRecordWire {
    let status = match record.status() {
        UsageStatus::Completed => UsageStatusWire::Completed,
        UsageStatus::Incomplete => UsageStatusWire::Incomplete,
        UsageStatus::Failed => UsageStatusWire::Failed,
    };
    let attribution = record.attribution();
    UsageRecordWire::new(
        record.id().as_str().to_owned(),
        record.timestamp_unix_ms(),
        attribution.user_id().as_str().to_owned(),
        attribution.downstream_key_id().as_str().to_owned(),
        attribution.upstream_key_id().as_str().to_owned(),
        attribution.session_id().as_str().to_owned(),
        protocol_to_wire(record.protocol()),
        status,
        record.total_ms(),
    )
    .with_provider(attribution.provider())
    .with_model(record.model().map(str::to_owned))
    .with_tokens(
        record.input_tokens(),
        record.output_tokens(),
        record.reasoning_tokens(),
        record.cache_read_tokens(),
        record.cache_write_tokens(),
    )
    .with_cost_micro_usd(record.cost().map(|cost| cost.value()))
    .with_billing_source(record.billing_source().map(str::to_owned))
    .with_allowance(record.allowance())
    .with_first_byte_ms(record.first_byte_ms())
}

/// Builds the forwarder usage sink reporting to the console service.
///
/// The sink is synchronous fire-and-forget (it may run from `Drop` on
/// downstream disconnect): each record spawns one bounded-retry delivery
/// task on the current runtime. Without a runtime the record drops with a
/// warning, exactly the local-append sink's degradation shape.
pub fn remote_usage_sink(client: InternalClient) -> UsageSink {
    remote_usage_sink_with_rollup(client, Arc::new(UsageRollupAccumulator::new()))
}

/// Builds the forwarder usage sink that both enqueues live records for
/// `POST /proxy/usage/report` and records them synchronously into the
/// shared [`UsageRollupAccumulator`].
pub fn remote_usage_sink_with_rollup(
    client: InternalClient,
    accumulator: Arc<UsageRollupAccumulator>,
) -> UsageSink {
    Arc::new(move |record, trace| {
        accumulator.record(&record);
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            tracing::warn!("usage record dropped: no tokio runtime at finalization");
            return;
        };
        let client = client.clone();
        handle.spawn(async move {
            deliver_with_retry(client, record, trace).await;
        });
    })
}

/// Delivers one record with bounded retry; exhaustion drops it with a
/// warning log per the accepted loss window of the spec.
async fn deliver_with_retry(client: InternalClient, record: UsageRecord, trace: TracePayload) {
    let wire = to_wire(&record)
        .with_request_body(trace.request_body)
        .with_response_body(trace.response_body);
    let request = UsageReportRequest::new(wire);
    for attempt in 1..=REPORT_MAX_ATTEMPTS {
        match client.report(&request).await {
            Ok(_) => return,
            Err(error) => {
                tracing::info!(code = error.code(), attempt, "usage report delivery failed");
                if attempt < REPORT_MAX_ATTEMPTS {
                    tokio::time::sleep(std::time::Duration::from_millis(REPORT_RETRY_BACKOFF_MS))
                        .await;
                }
            }
        }
    }
    tracing::warn!(
        record_id = record.id().as_str(),
        "usage report dropped after retry exhaustion; record lost"
    );
}

type RollupKey = (
    String,
    UserId,
    DownstreamKeyId,
    Option<String>,
    ProtocolFamily,
    String,
);

/// Thread-safe in-memory accumulator for 60s usage rollup batches.
#[derive(Debug, Default)]
pub struct UsageRollupAccumulator {
    buckets: Mutex<HashMap<RollupKey, UsageCounters>>,
}

impl UsageRollupAccumulator {
    /// Creates an empty rollup accumulator.
    pub fn new() -> Self {
        Self::default()
    }

    /// Synchronously records one completed, incomplete, or failed usage record.
    pub fn record(&self, record: &UsageRecord) {
        let key = (
            utc_day_key(record.timestamp_unix_ms()),
            record.attribution().user_id().clone(),
            record.attribution().downstream_key_id().clone(),
            record.model().map(str::to_owned),
            record.protocol(),
            record.provider().to_owned(),
        );
        self.buckets.lock().entry(key).or_default().record(record);
    }

    /// Drains all non-empty buckets into a [`UsageRollupRequest`], or returns
    /// `None` if nothing has accumulated since the last drain.
    pub fn drain_batch(&self, batch_id: String) -> Option<UsageRollupRequest> {
        let drained = {
            let mut guard = self.buckets.lock();
            if guard.is_empty() {
                return None;
            }
            std::mem::take(&mut *guard)
        };
        let entries = drained
            .into_iter()
            .map(
                |((utc_day, user_id, downstream_key_id, model, protocol, provider), c)| {
                    UsageRollupEntryWire::new(
                        utc_day,
                        user_id.as_str().to_owned(),
                        downstream_key_id.as_str().to_owned(),
                        model,
                        protocol_to_wire(protocol),
                        c.requests.saturating_add(c.failed_requests),
                        c.requests,
                        c.input_tokens,
                        c.output_tokens,
                        c.reasoning_tokens,
                        c.cache_read_tokens,
                        c.cache_write_tokens,
                        c.cost_micro_usd,
                        c.allowance,
                    )
                    .with_provider(provider)
                    .with_extended_metrics(
                        c.incomplete_requests,
                        c.failed_requests,
                        c.first_byte_ms_sum,
                        c.first_byte_count,
                        c.total_ms_sum,
                        c.gen_ms_sum,
                        c.gen_output_tokens,
                        c.cost_known_requests,
                    )
                },
            )
            .collect();
        Some(UsageRollupRequest::new(batch_id, entries))
    }
}

fn protocol_to_wire(protocol: ProtocolFamily) -> ProtocolWire {
    match protocol {
        ProtocolFamily::AnthropicMessages => ProtocolWire::Messages,
        ProtocolFamily::OpenAiResponses => ProtocolWire::Responses,
        ProtocolFamily::OpenAiChatCompletions => ProtocolWire::ChatCompletions,
    }
}

#[cfg(test)]
mod tests {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_kernel_keypool::{KeyId, SessionId};
    use ocp_kernel_metering::{
        Attribution, RequestTiming, UsageRecordId, UsageStatus, record_from_observation,
    };
    use ocp_pipeline_core::{ObservedTokens, ProtocolFamily, UsageObservation};

    use super::*;

    fn record(
        protocol: ProtocolFamily,
        status: UsageStatus,
        tokens: ObservedTokens,
    ) -> UsageRecord {
        let observation = UsageObservation::new(
            protocol,
            Some("gpt-test".to_owned()),
            tokens,
            None,
            None,
            None,
        );
        record_from_observation(
            UsageRecordId::new("ur-1"),
            &observation,
            Attribution::new(
                UserId::new("user-1"),
                DownstreamKeyId::new("dk-1"),
                KeyId::new("uk-1"),
                SessionId::new("sess-1"),
            ),
            RequestTiming::new(1_700_000_000_000, Some(120), 1_240),
            status,
        )
        .expect("record")
    }

    #[test]
    fn conversion_maps_protocol_and_status_wire_keys() {
        let cases = [
            (
                ProtocolFamily::AnthropicMessages,
                UsageStatus::Completed,
                ProtocolWire::Messages,
                UsageStatusWire::Completed,
            ),
            (
                ProtocolFamily::OpenAiResponses,
                UsageStatus::Incomplete,
                ProtocolWire::Responses,
                UsageStatusWire::Incomplete,
            ),
            (
                ProtocolFamily::OpenAiChatCompletions,
                UsageStatus::Failed,
                ProtocolWire::ChatCompletions,
                UsageStatusWire::Failed,
            ),
        ];
        for (protocol, status, want_protocol, want_status) in cases {
            let wire = to_wire(&record(
                protocol,
                status,
                ObservedTokens::new(None, None, None, None, None),
            ));
            assert_eq!(
                wire.protocol(),
                want_protocol,
                "case=protocol-{want_protocol:?}"
            );
            assert_eq!(wire.status(), want_status, "case=status-{want_status:?}");
        }
    }

    #[test]
    fn conversion_mirrors_attribution_and_observations() {
        let wire = to_wire(&record(
            ProtocolFamily::OpenAiChatCompletions,
            UsageStatus::Completed,
            ObservedTokens::new(Some(10), Some(20), Some(3), Some(4), Some(5)),
        ));
        assert_eq!(wire.id(), "ur-1", "case=id");
        assert_eq!(wire.provider(), "opencode-go", "case=provider");
        assert_eq!(wire.user_id(), "user-1", "case=user");
        assert_eq!(wire.downstream_key_id(), "dk-1", "case=dk");
        assert_eq!(wire.upstream_key_id(), "uk-1", "case=uk");
        assert_eq!(wire.session_id(), "sess-1", "case=session");
        assert_eq!(wire.model(), Some("gpt-test"), "case=model");
        assert_eq!(wire.input_tokens(), Some(10), "case=input");
        assert_eq!(wire.output_tokens(), Some(20), "case=output");
        assert_eq!(wire.reasoning_tokens(), Some(3), "case=reasoning");
        assert_eq!(wire.cache_read_tokens(), Some(4), "case=cache-read");
        assert_eq!(wire.cache_write_tokens(), Some(5), "case=cache-write");
        assert_eq!(wire.first_byte_ms(), Some(120), "case=first-byte");
        assert_eq!(wire.total_ms(), 1_240, "case=total");
        assert_eq!(wire.timestamp_unix_ms(), 1_700_000_000_000, "case=ts");
        // Unobserved extensions stay absent, matching the metering schema.
        assert_eq!(wire.cost_micro_usd(), None, "case=cost-absent");
        assert_eq!(wire.billing_source(), None, "case=billing-absent");
        assert_eq!(wire.allowance(), None, "case=allowance-absent");
        assert_eq!(wire.request_body(), None, "case=request-body-absent");
        assert_eq!(wire.response_body(), None, "case=response-body-absent");

        let traced = wire
            .with_request_body(Some("{\"model\":\"gpt-test\"}".to_owned()))
            .with_response_body(Some("{\"id\":\"resp-1\"}".to_owned()));
        assert_eq!(
            traced.request_body(),
            Some("{\"model\":\"gpt-test\"}"),
            "case=request-body-present"
        );
        assert_eq!(
            traced.response_body(),
            Some("{\"id\":\"resp-1\"}"),
            "case=response-body-present"
        );
    }

    #[test]
    fn accumulator_aggregates_and_drains() {
        let acc = UsageRollupAccumulator::new();
        assert!(acc.drain_batch("empty".to_owned()).is_none());

        let completed = record(
            ProtocolFamily::AnthropicMessages,
            UsageStatus::Completed,
            ObservedTokens::new(Some(10), Some(20), Some(2), Some(3), Some(4)),
        );
        let incomplete = record(
            ProtocolFamily::AnthropicMessages,
            UsageStatus::Incomplete,
            ObservedTokens::new(Some(4), Some(6), None, None, None),
        );
        let failed = record(
            ProtocolFamily::AnthropicMessages,
            UsageStatus::Failed,
            ObservedTokens::new(Some(5), Some(0), None, None, None),
        );
        acc.record(&completed);
        acc.record(&incomplete);
        acc.record(&failed);

        let batch = acc.drain_batch("b-1".to_owned()).expect("non-empty batch");
        assert_eq!(batch.batch_id(), "b-1");
        assert_eq!(batch.entries().len(), 1);
        let entry = &batch.entries()[0];
        assert_eq!(entry.utc_day(), "2023-11-14");
        assert_eq!(entry.user_id(), "user-1");
        assert_eq!(entry.downstream_key_id(), "dk-1");
        assert_eq!(entry.model(), Some("gpt-test"));
        assert_eq!(entry.protocol(), ProtocolWire::Messages);
        assert_eq!(entry.provider(), "opencode-go");
        assert_eq!(entry.requests(), 3);
        assert_eq!(entry.completed_or_incomplete(), 2);
        assert_eq!(entry.incomplete_requests(), 1);
        assert_eq!(entry.failed_requests(), 1);
        assert_eq!(entry.input_tokens(), 19);
        assert_eq!(entry.output_tokens(), 26);
        assert_eq!(entry.reasoning_tokens(), 2);
        assert_eq!(entry.cache_read_tokens(), 3);
        assert_eq!(entry.cache_write_tokens(), 4);
        assert_eq!(entry.first_byte_ms_sum(), 360);
        assert_eq!(entry.first_byte_count(), 3);
        assert_eq!(entry.total_ms_sum(), 3_720);
        assert_eq!(entry.gen_ms_sum(), 3_360);
        assert_eq!(entry.gen_output_tokens(), 26);
        assert_eq!(entry.cost_known_requests(), 0);

        // Drained accumulator is empty.
        assert!(acc.drain_batch("b-2".to_owned()).is_none());
    }
}
