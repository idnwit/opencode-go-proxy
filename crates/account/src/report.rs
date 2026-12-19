//! `POST /proxy/usage/report` and `POST /proxy/usage/rollup`:
//! live request ring-buffer ingestion and durable rollup persistence.
//!
//! `docs/specs/core/06-account-service.md` usage-report rule 2: delivery is
//! at-least-once with bounded retry; the console service deduplicates by
//! record id. Per-request reports feed the in-memory [`RequestRingBuffer`]
//! for live-view inspection without writing per-request rows to durable
//! storage. Aggregated usage rollups persist idempotently via
//! `UsageStore::upsert_usage_rollups` keyed by `batch_id`.

use parking_lot::Mutex;
use std::collections::{HashSet, VecDeque};

use ocp_internal_api::{
    ProtocolWire, UsageRecordWire, UsageReportResponse, UsageRollupEntryWire, UsageRollupRequest,
    UsageRollupResponse, UsageStatusWire,
};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageStatus;
use ocp_metrics_engine::{IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{DEFAULT_PROVIDER, TimeSeriesStore, UsageRollupDelta, UsageStore};

use crate::error::AccountError;
use crate::ring_buffer::{LiveRequestEntry, RequestRingBuffer};

/// Bounded dedupe window: distinct record ids remembered for effectively-once
/// ingestion. Sized far above the retry budget times expected report rate.
const DEDUPE_CAPACITY: usize = 100_000;
const MAX_LABEL_VALUE_LEN: usize = 128;

/// Combined dedupe state behind one lock: the id set plus the FIFO order
/// used for capacity eviction. One lock keeps the two halves consistent —
/// check-and-insert must be atomic for idempotent ingestion.
#[derive(Default)]
struct DedupeState {
    seen: HashSet<String>,
    order: VecDeque<String>,
}

/// Bounded in-memory dedupe set for usage-record ids.
///
/// Interior mutability is a scope-local `Mutex` per `.rules/architecture.md`
/// §Ownership: guards acquire and release inside single synchronous
/// functions, never across an await point or I/O.
pub struct ReportDedupe {
    state: Mutex<DedupeState>,
}

impl ReportDedupe {
    /// Creates an empty dedupe window.
    pub fn new() -> Self {
        Self {
            state: Mutex::new(DedupeState::default()),
        }
    }

    /// Returns whether `id` was already successfully ingested.
    fn contains(&self, id: &str) -> bool {
        self.state.lock().seen.contains(id)
    }

    /// Records one id after its append succeeded.
    fn insert(&self, id: &str) {
        let mut state = self.state.lock();
        state.seen.insert(id.to_owned());
        state.order.push_back(id.to_owned());
        while state.order.len() > DEDUPE_CAPACITY {
            if let Some(evicted) = state.order.pop_front() {
                state.seen.remove(&evicted);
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

/// Persists one pre-aggregated usage rollup batch idempotently and dual-writes
/// counter samples to the time-series store.
pub async fn rollup<S>(
    storage: &S,
    now_unix_s: u64,
    request: &UsageRollupRequest,
) -> Result<UsageRollupResponse, AccountError>
where
    S: UsageStore + TimeSeriesStore,
{
    let deltas: Vec<UsageRollupDelta> = request.entries().iter().map(map_rollup_delta).collect();
    storage
        .upsert_usage_rollups(request.batch_id(), &deltas)
        .await?;
    let points = build_timeseries_points(now_unix_s, request.entries());
    storage
        .ingest_batch(request.batch_id(), now_unix_s, &points)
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

fn protocol_label(protocol: ProtocolWire) -> &'static str {
    match protocol {
        ProtocolWire::Messages => "messages",
        ProtocolWire::Responses => "responses",
        ProtocolWire::ChatCompletions => "chat-completions",
    }
}

fn build_timeseries_points(now_unix_s: u64, entries: &[UsageRollupEntryWire]) -> Vec<IngestPoint> {
    // docs/specs/core/07-timeseries-metrics.md phase 4: dual-write is
    // minute-grain. Points are stamped at the batch wall-clock minute, not
    // the rollup's utc_day midnight; ingestion aligns them into 1m buckets.
    let timestamp_unix_s = now_unix_s;
    let mut points = Vec::new();
    for entry in entries {
        let user_id = entry.user_id();
        let downstream_key_id = entry.downstream_key_id();
        let provider = if entry.provider().is_empty() {
            DEFAULT_PROVIDER
        } else {
            entry.provider()
        };
        let model = entry.model().filter(|m| !m.is_empty()).unwrap_or("unknown");
        let protocol = protocol_label(entry.protocol());

        let completed = entry
            .completed_or_incomplete()
            .saturating_sub(entry.incomplete_requests());
        for (status, count) in [
            ("completed", completed),
            ("incomplete", entry.incomplete_requests()),
            ("failed", entry.failed_requests()),
        ] {
            push_counter_point(
                &mut points,
                "ocp_requests_total",
                &[
                    ("user_id", user_id),
                    ("downstream_key_id", downstream_key_id),
                    ("provider", provider),
                    ("model", model),
                    ("protocol", protocol),
                    ("status", status),
                ],
                timestamp_unix_s,
                count,
            );
        }

        for (token_kind, count) in [
            ("input", entry.input_tokens()),
            ("output", entry.output_tokens()),
            ("reasoning", entry.reasoning_tokens()),
            ("cache_read", entry.cache_read_tokens()),
            ("cache_write", entry.cache_write_tokens()),
        ] {
            push_counter_point(
                &mut points,
                "ocp_tokens_total",
                &[
                    ("user_id", user_id),
                    ("provider", provider),
                    ("model", model),
                    ("token_kind", token_kind),
                ],
                timestamp_unix_s,
                count,
            );
        }

        push_counter_point(
            &mut points,
            "ocp_cost_micro_usd_total",
            &[
                ("user_id", user_id),
                ("provider", provider),
                ("model", model),
            ],
            timestamp_unix_s,
            entry.cost_micro_usd(),
        );
    }
    points
}

fn push_counter_point(
    out: &mut Vec<IngestPoint>,
    metric_name: &str,
    raw_labels: &[(&str, &str)],
    timestamp_unix_s: u64,
    value: u64,
) {
    if value == 0 {
        return;
    }
    let metric = match MetricName::new(metric_name) {
        Ok(metric) => metric,
        Err(error) => {
            tracing::warn!(metric = metric_name, error = %error, "skipping invalid time-series metric");
            return;
        }
    };
    let mut labels = Vec::with_capacity(raw_labels.len());
    for (key, raw_value) in raw_labels {
        let sanitized = sanitize_label_value(raw_value);
        match Label::new(key, sanitized) {
            Ok(label) => labels.push(label),
            Err(error) => {
                tracing::warn!(
                    metric = metric_name,
                    label_key = key,
                    error = %error,
                    "skipping time-series point with invalid label"
                );
                return;
            }
        }
    }
    let label_set = match LabelSet::new(labels) {
        Ok(set) => set,
        Err(error) => {
            tracing::warn!(
                metric = metric_name,
                error = %error,
                "skipping time-series point with invalid label set"
            );
            return;
        }
    };
    out.push(IngestPoint {
        series: SeriesKey::new(metric, label_set),
        timestamp_unix_s,
        value: SampleValue::Counter(value),
    });
}

fn sanitize_label_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_LABEL_VALUE_LEN));
    for ch in raw.chars() {
        if ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > MAX_LABEL_VALUE_LEN {
            break;
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests;
