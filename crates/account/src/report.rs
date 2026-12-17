//! `POST /internal/usage/report`: idempotent usage-record ingestion.
//!
//! `docs/specs/core/06-account-service.md` usage-report rule 2: delivery is
//! at-least-once with bounded retry; the account service deduplicates by
//! record id, giving effectively-once records.
//!
//! Dedupe design: storage enforces record-id uniqueness atomically
//! (`UsageStore::append_usage`: an already-stored id returns
//! `StorageError::Conflict` and stores nothing). That is the durable answer:
//! duplicate delivery is idempotent across restarts, dedupe-window eviction,
//! and concurrent deliveries. `ReportDedupe` remains an in-memory bounded
//! fast path that avoids storage round-trips for recent duplicates; ids enter
//! it only after append success or conflict, so a failed append never poisons
//! a later retry. A `Conflict` response means the record is already stored,
//! so ingestion treats it as an idempotent success no-op.

use std::collections::{HashSet, VecDeque};
use std::sync::Mutex;

use ocp_internal_api::{ProtocolWire, UsageRecordWire, UsageReportResponse, UsageStatusWire};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId, UsageStatus};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{StorageError, UsageStore};

use crate::error::AccountError;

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

/// Ingests one usage report idempotently.
///
/// Duplicate delivery of an already-ingested record id is a success no-op:
/// the proxy stops retrying on any success response, whether the record was
/// new or a duplicate.
pub async fn report<S>(
    storage: &S,
    dedupe: &ReportDedupe,
    wire: &UsageRecordWire,
) -> Result<UsageReportResponse, AccountError>
where
    S: UsageStore,
{
    if dedupe.contains(wire.id()) {
        return Ok(UsageReportResponse::default());
    }
    let record = map_record(wire)?;
    match storage.append_usage(record).await {
        Ok(()) => {}
        // Already durably stored: duplicate delivery is success, not failure.
        Err(StorageError::Conflict) => {}
        Err(error) => return Err(error.into()),
    }
    // Mark only after success or conflict: a failed append never reaches
    // this point, so the proxy's bounded retry gets another chance.
    dedupe.insert(wire.id());
    Ok(UsageReportResponse::default())
}

/// Maps the wire record schema onto the kernel usage record.
fn map_record(wire: &UsageRecordWire) -> Result<UsageRecord, AccountError> {
    let attribution = Attribution::new(
        UserId::new(wire.user_id()),
        DownstreamKeyId::new(wire.downstream_key_id()),
        KeyId::new(wire.upstream_key_id()),
        SessionId::new(wire.session_id()),
    );
    Ok(UsageRecord::from_parts(
        UsageRecordId::new(wire.id()),
        wire.timestamp_unix_ms(),
        attribution,
        map_protocol(wire.protocol()),
        wire.model().map(str::to_owned),
        wire.input_tokens(),
        wire.output_tokens(),
        wire.reasoning_tokens(),
        wire.cache_read_tokens(),
        wire.cache_write_tokens(),
        wire.cost_micro_usd().map(MicroUsd::new),
        wire.billing_source().map(str::to_owned),
        wire.allowance(),
        map_status(wire.status()),
        wire.first_byte_ms(),
        wire.total_ms(),
    ))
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
