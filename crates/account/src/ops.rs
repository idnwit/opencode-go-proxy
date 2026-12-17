//! Static proxy API operation port consumed by the axum handlers.
//!
//! Each operation is a `+ Send` RPITIT method: generic transport code can
//! require `Send` without collapsing concrete services into boxed closures.
//! [`crate::AccountCore`] implements this port over the selected storage
//! adapter; composition roots pass the concrete `Arc<AccountCore<_>>` to
//! [`crate::proxy_router`].

use std::future::Future;

use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, UsageReportRequest, UsageReportResponse, UsageRollupRequest,
    UsageRollupResponse, ValidateRequest, ValidateResponse,
};

use crate::error::AccountError;

/// Proxy API operations exposed to the HTTP transport.
pub trait AccountOperations {
    /// Validates one downstream key hash and computes the quota verdict.
    fn validate(
        &self,
        request: ValidateRequest,
    ) -> impl Future<Output = Result<ValidateResponse, AccountError>> + Send;

    /// Ingests one usage report idempotently.
    fn report(
        &self,
        request: UsageReportRequest,
    ) -> impl Future<Output = Result<UsageReportResponse, AccountError>> + Send;

    /// Ingests one pre-aggregated usage rollup batch idempotently.
    fn rollup(
        &self,
        request: UsageRollupRequest,
    ) -> impl Future<Output = Result<UsageRollupResponse, AccountError>> + Send;

    /// Applies one pool-sync round.
    fn sync(
        &self,
        request: PoolSyncRequest,
    ) -> impl Future<Output = Result<PoolSyncResponse, AccountError>> + Send;
}
