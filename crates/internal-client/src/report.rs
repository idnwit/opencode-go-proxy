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
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

use ocp_edge_forward::{TracePayload, UsageSink};
use ocp_internal_api::{
    ProtocolWire, UsageRecordWire, UsageReportRequest, UsageRollupEntryWire, UsageRollupRequest,
    UsageStatusWire,
};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_metering::{UsageRecord, UsageStatus};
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
    let protocol = match record.protocol() {
        ProtocolFamily::AnthropicMessages => ProtocolWire::Messages,
        ProtocolFamily::OpenAiResponses => ProtocolWire::Responses,
        ProtocolFamily::OpenAiChatCompletions => ProtocolWire::ChatCompletions,
    };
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
        protocol,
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

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct RollupCounters {
    requests: u64,
    completed_or_incomplete: u64,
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

/// Thread-safe in-memory accumulator for 60s usage rollup batches.
#[derive(Debug, Default)]
pub struct UsageRollupAccumulator {
    buckets: Mutex<HashMap<RollupKey, RollupCounters>>,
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
        let mut guard = self.buckets.lock();
        let counters = guard.entry(key).or_default();
        counters.requests = counters.requests.saturating_add(1);
        match record.status() {
            UsageStatus::Completed => {
                counters.completed_or_incomplete =
                    counters.completed_or_incomplete.saturating_add(1);
            }
            UsageStatus::Incomplete => {
                counters.completed_or_incomplete =
                    counters.completed_or_incomplete.saturating_add(1);
                counters.incomplete_requests = counters.incomplete_requests.saturating_add(1);
            }
            UsageStatus::Failed => {
                counters.failed_requests = counters.failed_requests.saturating_add(1);
            }
        }
        counters.input_tokens = counters
            .input_tokens
            .saturating_add(record.input_tokens().unwrap_or(0));
        counters.output_tokens = counters
            .output_tokens
            .saturating_add(record.output_tokens().unwrap_or(0));
        counters.reasoning_tokens = counters
            .reasoning_tokens
            .saturating_add(record.reasoning_tokens().unwrap_or(0));
        counters.cache_read_tokens = counters
            .cache_read_tokens
            .saturating_add(record.cache_read_tokens().unwrap_or(0));
        counters.cache_write_tokens = counters
            .cache_write_tokens
            .saturating_add(record.cache_write_tokens().unwrap_or(0));
        counters.cost_micro_usd = counters
            .cost_micro_usd
            .saturating_add(record.cost().map(|c| c.value()).unwrap_or(0));
        if record.cost().is_some() {
            counters.cost_known_requests = counters.cost_known_requests.saturating_add(1);
        }
        counters.allowance = counters
            .allowance
            .saturating_add(record.allowance().unwrap_or(0));
        if let Some(fb) = record.first_byte_ms() {
            counters.first_byte_ms_sum = counters.first_byte_ms_sum.saturating_add(fb);
            counters.first_byte_count = counters.first_byte_count.saturating_add(1);
            if record.total_ms() >= fb {
                let gen_ms = record.total_ms() - fb;
                if gen_ms > 0 {
                    counters.gen_ms_sum = counters.gen_ms_sum.saturating_add(gen_ms);
                    counters.gen_output_tokens = counters
                        .gen_output_tokens
                        .saturating_add(record.output_tokens().unwrap_or(0));
                }
            }
        }
        counters.total_ms_sum = counters.total_ms_sum.saturating_add(record.total_ms());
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
                        c.requests,
                        c.completed_or_incomplete,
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

    /// Merges entries back into the accumulator after a failed rollup flush.
    pub fn merge_entries(&self, entries: Vec<UsageRollupEntryWire>) {
        let mut guard = self.buckets.lock();
        for entry in entries {
            let key = (
                entry.utc_day().to_owned(),
                UserId::new(entry.user_id().to_owned()),
                DownstreamKeyId::new(entry.downstream_key_id().to_owned()),
                entry.model().map(str::to_owned),
                protocol_from_wire(entry.protocol()),
                entry.provider().to_owned(),
            );
            let counters = guard.entry(key).or_default();
            counters.requests = counters.requests.saturating_add(entry.requests());
            counters.completed_or_incomplete = counters
                .completed_or_incomplete
                .saturating_add(entry.completed_or_incomplete());
            counters.incomplete_requests = counters
                .incomplete_requests
                .saturating_add(entry.incomplete_requests());
            counters.failed_requests = counters
                .failed_requests
                .saturating_add(entry.failed_requests());
            counters.input_tokens = counters.input_tokens.saturating_add(entry.input_tokens());
            counters.output_tokens = counters.output_tokens.saturating_add(entry.output_tokens());
            counters.reasoning_tokens = counters
                .reasoning_tokens
                .saturating_add(entry.reasoning_tokens());
            counters.cache_read_tokens = counters
                .cache_read_tokens
                .saturating_add(entry.cache_read_tokens());
            counters.cache_write_tokens = counters
                .cache_write_tokens
                .saturating_add(entry.cache_write_tokens());
            counters.cost_micro_usd = counters
                .cost_micro_usd
                .saturating_add(entry.cost_micro_usd());
            counters.allowance = counters.allowance.saturating_add(entry.allowance());
            counters.first_byte_ms_sum = counters
                .first_byte_ms_sum
                .saturating_add(entry.first_byte_ms_sum());
            counters.first_byte_count = counters
                .first_byte_count
                .saturating_add(entry.first_byte_count());
            counters.total_ms_sum = counters.total_ms_sum.saturating_add(entry.total_ms_sum());
            counters.gen_ms_sum = counters.gen_ms_sum.saturating_add(entry.gen_ms_sum());
            counters.gen_output_tokens = counters
                .gen_output_tokens
                .saturating_add(entry.gen_output_tokens());
            counters.cost_known_requests = counters
                .cost_known_requests
                .saturating_add(entry.cost_known_requests());
        }
    }
}

/// Spawns the periodic usage rollup flush loop on the current tokio runtime.
///
/// Every `interval_secs`, drains [`UsageRollupAccumulator`] and posts
/// `POST /proxy/usage/rollup` with bounded retry. If all attempts fail,
/// entries are merged back into the accumulator for the next cycle.
pub fn spawn_usage_rollup_loop(
    client: Arc<InternalClient>,
    accumulator: Arc<UsageRollupAccumulator>,
    interval_secs: u64,
) {
    static BATCH_SEQ: AtomicU64 = AtomicU64::new(1);
    let interval = std::time::Duration::from_secs(interval_secs.max(1));
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(interval).await;
            let seq = BATCH_SEQ.fetch_add(1, Ordering::Relaxed);
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let batch_id = format!("rollup-{now_ms}-{seq}");
            let Some(request) = accumulator.drain_batch(batch_id) else {
                continue;
            };
            flush_rollup_batch(&client, &accumulator, request).await;
        }
    });
}

/// Delivers one rollup batch with bounded retry; on exhaustion the entries
/// merge back into the accumulator for the next cycle.
async fn flush_rollup_batch(
    client: &InternalClient,
    accumulator: &UsageRollupAccumulator,
    request: UsageRollupRequest,
) {
    for attempt in 1..=REPORT_MAX_ATTEMPTS {
        match client.rollup(&request).await {
            Ok(_) => return,
            Err(error) => {
                tracing::info!(
                    code = error.code(),
                    attempt,
                    batch_id = request.batch_id(),
                    "usage rollup delivery failed"
                );
                if attempt < REPORT_MAX_ATTEMPTS {
                    tokio::time::sleep(std::time::Duration::from_millis(REPORT_RETRY_BACKOFF_MS))
                        .await;
                }
            }
        }
    }
    tracing::warn!(
        batch_id = request.batch_id(),
        entries = request.entries().len(),
        "usage rollup delivery failed after retries; merging counters back"
    );
    accumulator.merge_entries(request.into_parts().1);
}

fn protocol_to_wire(protocol: ProtocolFamily) -> ProtocolWire {
    match protocol {
        ProtocolFamily::AnthropicMessages => ProtocolWire::Messages,
        ProtocolFamily::OpenAiResponses => ProtocolWire::Responses,
        ProtocolFamily::OpenAiChatCompletions => ProtocolWire::ChatCompletions,
    }
}

fn protocol_from_wire(protocol: ProtocolWire) -> ProtocolFamily {
    match protocol {
        ProtocolWire::Messages => ProtocolFamily::AnthropicMessages,
        ProtocolWire::Responses => ProtocolFamily::OpenAiResponses,
        ProtocolWire::ChatCompletions => ProtocolFamily::OpenAiChatCompletions,
    }
}

fn utc_day_key(unix_ms: u64) -> String {
    const DAY_MS: u64 = 86_400_000;
    let days = i64::try_from(unix_ms / DAY_MS).unwrap_or(i64::MAX);
    let (year, year_remaining) = year_from_days(days);
    let (month, month_remaining) = month_from_days(year, year_remaining);
    let day = month_remaining + 1;
    format!("{year:04}-{month:02}-{day:02}")
}

/// Resolves the year containing day `days` since the unix epoch, returning
/// the year and the zero-based day count within it.
fn year_from_days(days: i64) -> (i64, i64) {
    let cycles = days / 146_097;
    let mut year = 1970 + cycles * 400;
    let mut remaining = days - cycles * 146_097;
    loop {
        let year_len = if is_leap_year(year) { 366 } else { 365 };
        if remaining < year_len {
            return (year, remaining);
        }
        remaining -= year_len;
        year += 1;
    }
}

/// The length in days of `month` in `year`.
fn month_len(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if is_leap_year(year) => 29,
        _ => 28,
    }
}

/// Resolves the month containing the zero-based day-of-year `remaining`,
/// returning the one-based month and the zero-based day within it.
fn month_from_days(year: i64, mut remaining: i64) -> (i64, i64) {
    let mut month = 1i64;
    loop {
        let len = month_len(year, month);
        if remaining < len {
            return (month, remaining);
        }
        remaining -= len;
        month += 1;
    }
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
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
    fn accumulator_aggregates_drains_and_merges_back() {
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

        // Merging entries back restores the bucket.
        acc.merge_entries(batch.into_parts().1);
        let restored = acc.drain_batch("b-3".to_owned()).expect("restored batch");
        assert_eq!(restored.entries()[0].requests(), 3);
        assert_eq!(restored.entries()[0].completed_or_incomplete(), 2);
        assert_eq!(restored.entries()[0].incomplete_requests(), 1);
        assert_eq!(restored.entries()[0].failed_requests(), 1);
        assert_eq!(restored.entries()[0].input_tokens(), 19);
        assert_eq!(restored.entries()[0].first_byte_ms_sum(), 360);
        assert_eq!(restored.entries()[0].gen_ms_sum(), 3_360);
        assert_eq!(restored.entries()[0].gen_output_tokens(), 26);
    }
}
