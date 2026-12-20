//! Synchronous usage-record construction and the fire-and-forget sink.
//!
//! Records are append-only and exactly-once per exchange
//! (docs/specs/core/04-metering.md invariants). Appending is a storage
//! concern outside the deterministic core: the sink is a synchronous
//! fire-and-forget closure injected by the composition root, so the exchange
//! can finalize from `Drop` when a downstream disconnect abandons the stream
//! without ever calling `cancel`. Metering never breaks forwarding: a sink
//! that drops or delays a record is acceptable, prompt payload is never
//! involved either way.

use std::sync::Arc;

use ocp_storage_contract::UsageStore;

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, UsageObservation};
use ocp_pipeline_transforms::SharedUsageExtension;

use crate::{ClockFn, IdGenFn};

/// Optional traced request and response bodies captured in memory when trace
/// mode is enabled.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TracePayload {
    /// Captured request body when tracing is enabled.
    pub request_body: Option<String>,
    /// Captured response body when tracing is enabled.
    pub response_body: Option<String>,
}

/// Fire-and-forget usage-record sink injected by the composition root.
///
/// [`spawn_usage_sink`] covers the standard spawn-onto-the-current-runtime
/// implementation over any storage adapter.
pub type UsageSink = Arc<dyn Fn(UsageRecord, TracePayload) + Send + Sync>;

/// Builds the standard usage sink that spawns each append on the current
/// tokio runtime. The storage handle is borrowed and cloned per record.
pub fn spawn_usage_sink<S>(storage: &Arc<S>) -> UsageSink
where
    S: UsageStore + Send + Sync + 'static,
{
    let storage = Arc::clone(storage);
    Arc::new(move |record, _trace| {
        let storage = Arc::clone(&storage);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if let Err(error) = UsageStore::append_usage(&*storage, record).await {
                    tracing::warn!(
                        code = error.code(),
                        "usage record append failed; dropping record"
                    );
                }
            });
        } else {
            tracing::warn!("usage record dropped: no tokio runtime at finalization");
        }
    })
}

/// Facts needed to build exactly one record for one exchange.
pub(crate) struct UsageFacts {
    pub(crate) provider: Option<String>,
    pub(crate) downstream_model: Option<String>,
    pub(crate) user_id: UserId,
    pub(crate) downstream_key_id: DownstreamKeyId,
    pub(crate) upstream_key_id: KeyId,
    pub(crate) session_id: SessionId,
    pub(crate) protocol: ProtocolFamily,
    pub(crate) request_model: Option<String>,
    pub(crate) started_at_unix_ms: u64,
    pub(crate) first_byte_ms: Option<u64>,
    pub(crate) request_body: Option<String>,
    /// Provider usage-extension handle injected by the composition root;
    /// the forwarder never constructs one itself.
    pub(crate) usage_extension: Option<SharedUsageExtension>,
}

/// Builds the record for one terminated exchange, or `None` when no model is
/// observable anywhere — the one field the schema cannot leave absent.
pub(crate) fn build_record(
    facts: &UsageFacts,
    observation: Option<&UsageObservation>,
    status: UsageStatus,
    clock: &ClockFn,
    ids: &IdGenFn,
) -> Option<UsageRecord> {
    let observation = effective_observation(facts, observation)?;
    let now_ms = clock();
    let timing = RequestTiming::new(
        facts.started_at_unix_ms,
        facts.first_byte_ms,
        now_ms.saturating_sub(facts.started_at_unix_ms),
    );
    let attribution = Attribution::new(
        facts.user_id.clone(),
        facts.downstream_key_id.clone(),
        facts.upstream_key_id.clone(),
        facts.session_id.clone(),
    );
    let attribution = match &facts.provider {
        Some(provider) => attribution.with_provider(provider),
        None => attribution,
    };
    match record_from_observation(
        UsageRecordId::new(ids()),
        &observation,
        attribution,
        timing,
        status,
    ) {
        Ok(record) => Some(record),
        Err(error) => {
            tracing::warn!(
                code = error.code(),
                "usage record construction failed; dropping record"
            );
            None
        }
    }
}

/// The record model comes from the request body per
/// docs/specs/core/04-metering.md schema; the wire observation's model is a
/// fallback. When no terminal usage was observed, an empty observation still
/// yields the status-only record the spec requires.
fn effective_observation(
    facts: &UsageFacts,
    observation: Option<&UsageObservation>,
) -> Option<UsageObservation> {
    match observation {
        Some(obs) => {
            let model = facts
                .downstream_model
                .clone()
                .or_else(|| facts.request_model.clone())
                .or_else(|| obs.model().map(str::to_owned))?;
            Some(UsageObservation::new(
                obs.protocol(),
                Some(model),
                ObservedTokens::new(
                    obs.input_tokens(),
                    obs.output_tokens(),
                    obs.reasoning_tokens(),
                    obs.cache_read_tokens(),
                    obs.cache_write_tokens(),
                ),
                obs.cost()
                    .map(|c| ObservedCost::from_decimal_lexeme(c.as_decimal_lexeme().to_owned())),
                obs.billing_source().map(str::to_owned),
                obs.allowance()
                    .map(|a| ObservedCost::from_decimal_lexeme(a.as_decimal_lexeme().to_owned())),
            ))
        }
        None => facts
            .downstream_model
            .clone()
            .or_else(|| facts.request_model.clone())
            .map(|model| {
                UsageObservation::new(
                    facts.protocol,
                    Some(model),
                    ObservedTokens::new(None, None, None, None, None),
                    None,
                    None,
                    None,
                )
            }),
    }
}

/// Emits one record through the sink when construction succeeds.
///
/// This is the exactly-once terminal-outcome point of every request, so the
/// ops counters of docs/specs/core/04-metering.md rule 2 count here: one
/// request-served per `(key, model, status)`, one generation-duration
/// observation for streams that ran, and one `client_abort` error when the
/// downstream gave up before completion.
#[allow(
    clippy::too_many_arguments,
    reason = "finalize is the single terminal-outcome fan-in"
)]
pub(crate) fn finalize(
    facts: &UsageFacts,
    observation: Option<&UsageObservation>,
    response_body: Option<String>,
    status: UsageStatus,
    clock: &ClockFn,
    ids: &IdGenFn,
    sink: &UsageSink,
    ops: &crate::ops::OpsCounters,
) {
    let model = facts
        .request_model
        .clone()
        .unwrap_or_else(|| "unknown".to_owned());
    let key = facts.upstream_key_id.as_str();
    ops.record_served(key, &model, status);
    if status != UsageStatus::Failed {
        let duration_ms = clock().saturating_sub(facts.started_at_unix_ms);
        ops.record_generation(key, &model, duration_ms);
    }
    if status == UsageStatus::Incomplete {
        // Incomplete means the downstream leg abandoned the stream — upstream
        // mid-stream failures finalize `failed` instead — so this is exactly
        // the client-abort class of the closed error set.
        ops.record_error(key, crate::ops::ErrorClass::ClientAbort, None);
    }
    if let Some(record) = build_record(facts, observation, status, clock, ids) {
        sink(
            record,
            TracePayload {
                request_body: facts.request_body.clone(),
                response_body,
            },
        );
    }
}
