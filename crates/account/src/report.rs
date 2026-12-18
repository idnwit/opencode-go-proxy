//! `POST /proxy/usage/report` and `POST /proxy/usage/rollup`:
//! live request ring-buffer ingestion and durable rollup persistence.
//!
//! `docs/specs/core/06-account-service.md` usage-report rule 2: delivery is
//! at-least-once with bounded retry; the console service deduplicates by
//! record id. Per-request reports feed the in-memory [`RequestRingBuffer`]
//! for live-view inspection without writing per-request rows to durable
//! storage. Aggregated usage rollups persist idempotently via
//! `UsageStore::upsert_usage_rollups` keyed by `batch_id`.

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

use ocp_internal_api::{
    ProtocolWire, UsageRecordWire, UsageReportResponse, UsageRollupEntryWire, UsageRollupRequest,
    UsageRollupResponse, UsageStatusWire,
};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{UsageRollupDelta, UsageStore};

use crate::error::AccountError;
use crate::ring_buffer::{LiveRequestEntry, RequestRingBuffer};

/// Bounded dedupe window: distinct record ids remembered for effectively-once
/// ingestion. Sized far above the retry budget times expected report rate.
const DEDUPE_CAPACITY: usize = 100_000;

/// Bounded in-memory dedupe set for usage-record ids.
///
/// Interior mutability is a `Mutex` held only for trivially non-blocking set
/// operations, never across an await; same bootstrap-adapter exception as
/// the in-memory storage backend.
pub struct ReportDedupe {
    seen: Mutex<HashSet<String>>,
    order: Mutex<VecDeque<String>>,
}

impl ReportDedupe {
    /// Creates an empty dedupe window.
    pub fn new() -> Self {
        Self {
            seen: Mutex::new(HashSet::new()),
            order: Mutex::new(VecDeque::new()),
        }
    }

    /// Returns whether `id` was already successfully ingested.
    ///
    /// A poisoned lock means a writer panicked mid-update; the conservative
    /// answer is to treat the id as new — a duplicate append is recoverable,
    /// a dropped record is silent data loss.
    fn contains(&self, id: &str) -> bool {
        self.seen
            .lock()
            .map(|seen| seen.contains(id))
            .unwrap_or(false)
    }

    /// Records one id after its append succeeded.
    fn insert(&self, id: &str) {
        let Ok(mut seen) = self.seen.lock() else {
            return;
        };
        seen.insert(id.to_owned());
        if let Ok(mut order) = self.order.lock() {
            order.push_back(id.to_owned());
            while order.len() > DEDUPE_CAPACITY {
                if let Some(evicted) = order.pop_front() {
                    seen.remove(&evicted);
                }
            }
        }
    }
}

impl Default for ReportDedupe {
    fn default() -> Self {
        Self::new()
    }
}

/// Ingests one usage report idempotently into the live request ring buffer.
///
/// Duplicate delivery of an already-ingested record id is a success no-op:
/// the proxy stops retrying on any success response, whether the record was
/// new or a duplicate.
pub async fn report(
    dedupe: &ReportDedupe,
    ring_buffer: &RequestRingBuffer,
    wire: &UsageRecordWire,
) -> Result<UsageReportResponse, AccountError> {
    if dedupe.contains(wire.id()) {
        return Ok(UsageReportResponse::default());
    }
    ring_buffer.push(map_live_entry(wire));
    dedupe.insert(wire.id());
    Ok(UsageReportResponse::default())
}

/// Persists one pre-aggregated usage rollup batch idempotently.
pub async fn rollup<S>(
    storage: &S,
    request: &UsageRollupRequest,
) -> Result<UsageRollupResponse, AccountError>
where
    S: UsageStore,
{
    let deltas: Vec<UsageRollupDelta> = request.entries().iter().map(map_rollup_delta).collect();
    storage
        .upsert_usage_rollups(request.batch_id(), &deltas)
        .await?;
    Ok(UsageRollupResponse::default())
}

/// Maps the wire record schema onto a live request ring-buffer entry.
fn map_live_entry(wire: &UsageRecordWire) -> LiveRequestEntry {
    LiveRequestEntry {
        id: wire.id().to_owned(),
        timestamp_unix_ms: wire.timestamp_unix_ms(),
        user_id: UserId::new(wire.user_id()),
        downstream_key_id: DownstreamKeyId::new(wire.downstream_key_id()),
        upstream_key_id: KeyId::new(wire.upstream_key_id()),
        session_id: wire.session_id().to_owned(),
        provider: wire.provider().to_owned(),
        protocol: map_protocol(wire.protocol()),
        model: wire.model().map(str::to_owned),
        input_tokens: wire.input_tokens(),
        output_tokens: wire.output_tokens(),
        reasoning_tokens: wire.reasoning_tokens(),
        cache_read_tokens: wire.cache_read_tokens(),
        cache_write_tokens: wire.cache_write_tokens(),
        cost_micro_usd: wire.cost_micro_usd(),
        billing_source: wire.billing_source().map(str::to_owned),
        allowance: wire.allowance(),
        status: map_status(wire.status()),
        first_byte_ms: wire.first_byte_ms(),
        total_ms: wire.total_ms(),
        request_body: wire.request_body().map(str::to_owned),
        response_body: wire.response_body().map(str::to_owned),
    }
}

/// Maps one wire rollup entry onto the storage rollup delta.
fn map_rollup_delta(entry: &UsageRollupEntryWire) -> UsageRollupDelta {
    UsageRollupDelta::new(
        entry.utc_day().to_owned(),
        UserId::new(entry.user_id()),
        DownstreamKeyId::new(entry.downstream_key_id()),
        entry.model().map(str::to_owned),
        map_protocol(entry.protocol()),
        entry.completed_or_incomplete(),
        entry.input_tokens(),
        entry.output_tokens(),
        entry.reasoning_tokens(),
        entry.cache_read_tokens(),
        entry.cache_write_tokens(),
        entry.cost_micro_usd(),
        entry.allowance(),
    )
    .with_provider(entry.provider())
    .with_incomplete_requests(entry.incomplete_requests())
    .with_failed_requests(entry.failed_requests())
    .with_first_byte_ms_sum(entry.first_byte_ms_sum())
    .with_first_byte_count(entry.first_byte_count())
    .with_total_ms_sum(entry.total_ms_sum())
    .with_gen_ms_sum(entry.gen_ms_sum())
    .with_gen_output_tokens(entry.gen_output_tokens())
    .with_cost_known_requests(entry.cost_known_requests())
}

fn map_protocol(protocol: ProtocolWire) -> ProtocolFamily {
    match protocol {
        ProtocolWire::Messages => ProtocolFamily::AnthropicMessages,
        ProtocolWire::Responses => ProtocolFamily::OpenAiResponses,
        ProtocolWire::ChatCompletions => ProtocolFamily::OpenAiChatCompletions,
    }
}

fn map_status(status: UsageStatusWire) -> UsageStatus {
    match status {
        UsageStatusWire::Completed => UsageStatus::Completed,
        UsageStatusWire::Incomplete => UsageStatus::Incomplete,
        UsageStatusWire::Failed => UsageStatus::Failed,
    }
}

#[cfg(test)]
mod tests;
