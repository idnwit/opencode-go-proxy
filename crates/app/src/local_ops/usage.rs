//! `usage` area of the local console operations.

use super::LocalConsole;
use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, ConsoleError, ConsoleIdentity, DashboardView,
    HistoryPage, IdentityDirectory, Period, RequestFilters, RequestRow, SessionVerifier,
    TokenUsageView,
};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore,
};

impl<S, V> LocalConsole<S, V>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + AliasStore
        + TimeSeriesStore
        + Clone
        + Send
        + Sync
        + 'static,
    V: SessionVerifier + IdentityDirectory + Send + Sync + 'static,
{
    pub(super) async fn op_dashboard(
        &self,
        identity: ConsoleIdentity,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<DashboardView, ConsoleError> {
        self.account
            .usecases
            .member_dashboard(&identity, period, model_filter)
            .await
    }

    pub(super) async fn op_token_usage(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<TokenUsageView, ConsoleError> {
        self.account
            .usecases
            .token_usage(&identity, &token, period, model_filter)
            .await
    }

    pub(super) async fn op_history(
        &self,
        identity: ConsoleIdentity,
        filters: RequestFilters,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        self.account
            .usecases
            .request_history(&identity, &filters, cursor.as_deref(), limit)
            .await
    }

    pub(super) async fn op_request_by_id(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<Option<RequestRow>, ConsoleError> {
        self.account.usecases.request_by_id(&identity, &id).await
    }

    pub(super) async fn op_fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<AdminFleetView, ConsoleError> {
        self.account.usecases.admin_fleet(&identity, period).await
    }

    pub(super) async fn op_member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<AdminMemberView, ConsoleError> {
        self.account
            .usecases
            .admin_member(&identity, &user, period, model_filter)
            .await
    }

    pub(super) async fn op_set_private_policy(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_private_policy(&identity, &user, policy)
            .await
    }

    pub(super) async fn op_members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminMemberRow>, ConsoleError> {
        self.account.usecases.admin_members_list(&identity).await
    }
}
