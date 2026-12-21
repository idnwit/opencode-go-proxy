//! [`AccountOperations`] implementation over the concrete [`AccountCore`].
//!
//! Each method delegates to the core helpers. The concrete storage type
//! stays generic; the `+ Send` RPITIT declarations prove every operation
//! future `Send`.

use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, UsageReportRequest, UsageReportResponse, UsageRollupRequest,
    UsageRollupResponse, ValidateRequest, ValidateResponse,
};
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, OpsCheckpointStore, QuotaStore, TimeSeriesStore,
    UsageStore,
};

use crate::core::{AccountCore, report_record, sync_round, validate_now};
use crate::error::AccountError;
use crate::ops::AccountOperations;

impl<S> AccountOperations for AccountCore<S>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + TimeSeriesStore
        + OpsCheckpointStore
        + AliasStore
        + Clone
        + Send
        + Sync
        + 'static,
{
    async fn validate(&self, request: ValidateRequest) -> Result<ValidateResponse, AccountError> {
        validate_now(self, &request).await
    }

    async fn report(
        &self,
        request: UsageReportRequest,
    ) -> Result<UsageReportResponse, AccountError> {
        report_record(self, &request).await
    }

    async fn rollup(
        &self,
        request: UsageRollupRequest,
    ) -> Result<UsageRollupResponse, AccountError> {
        self.rollup(request).await
    }

    async fn sync(&self, request: PoolSyncRequest) -> Result<PoolSyncResponse, AccountError> {
        sync_round(self, &request).await
    }
}
