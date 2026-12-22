//! The concrete account core: storage-backed services.
//!
//! Composition roots build one `AccountCore` over the selected storage port;
//! it implements [`crate::AccountOperations`] for the axum surfaces.
//! Everything here is deterministic-core: time is injected.

use std::sync::Arc;

use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, UsageReportRequest, UsageReportResponse, UsageRollupRequest,
    UsageRollupResponse, ValidateRequest, ValidateResponse,
};
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, OpsCheckpointStore, QuotaStore, TimeSeriesStore,
    UsageStore,
};

use crate::error::AccountError;
use crate::proxy::ClockSource;
use crate::report::ReportDedupe;
use crate::ring_buffer::RequestRingBuffer;
use crate::sync::RuntimeRegistry;
use crate::{report, sync, validate};

/// The storage-backed account core over one storage port.
///
/// The core holds no live key pool; it owns the last-known runtime state
/// reported by sync. Mutations propagate to the proxy through the next sync
/// round.
pub struct AccountCore<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    /// The storage port implementation backing every surface.
    pub storage: S,
    /// The bounded usage-report dedupe window.
    pub dedupe: ReportDedupe,
    /// Bounded in-memory ring buffer for live request observability.
    pub ring_buffer: Arc<RequestRingBuffer>,
    /// Last-known runtime pool state from sync reports.
    pub registry: RuntimeRegistry,
    /// The injected clock in unix seconds.
    pub clock: ClockSource,
}

impl<S> AccountCore<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    /// Builds the core services over one storage implementation.
    pub fn new(storage: S, clock: ClockSource) -> Self {
        Self {
            storage,
            dedupe: ReportDedupe::new(),
            ring_buffer: Arc::new(RequestRingBuffer::new()),
            registry: RuntimeRegistry::new(),
            clock,
        }
    }

    /// Returns the shared live-request ring buffer.
    pub fn ring_buffer(&self) -> &Arc<RequestRingBuffer> {
        &self.ring_buffer
    }
}

impl<S> AccountCore<S>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + TimeSeriesStore
        + Clone
        + Send
        + Sync
        + 'static,
{
    /// Ingests one pre-aggregated usage rollup batch idempotently.
    pub async fn rollup(
        &self,
        request: UsageRollupRequest,
    ) -> Result<UsageRollupResponse, AccountError> {
        report::rollup(&self.storage, (self.clock)(), &request).await
    }
}

/// Shared validate operation helper for [`crate::AccountOperations`] implementations.
pub(crate) async fn validate_now<S>(
    core: &AccountCore<S>,
    request: &ValidateRequest,
) -> Result<ValidateResponse, AccountError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    validate::validate(&core.storage, request, (core.clock)()).await
}

/// Shared usage-report operation helper for [`crate::AccountOperations`] implementations.
pub(crate) async fn report_record<S>(
    core: &AccountCore<S>,
    request: &UsageReportRequest,
) -> Result<UsageReportResponse, AccountError>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
{
    report::report(&core.dedupe, &core.ring_buffer, request.record()).await
}

/// Shared pool-sync operation helper for [`crate::AccountOperations`] implementations.
pub(crate) async fn sync_round<S>(
    core: &AccountCore<S>,
    request: &PoolSyncRequest,
) -> Result<PoolSyncResponse, AccountError>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + OpsCheckpointStore
        + AliasStore
        + Clone
        + Send
        + Sync
        + 'static,
{
    sync::sync(&core.storage, &core.registry, request, (core.clock)()).await
}
