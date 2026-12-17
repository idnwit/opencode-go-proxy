//! [`AccountOperations`] implementation over the concrete [`AccountCore`].
//!
//! Each method delegates to the core helpers, the reused console use cases,
//! or the machine admin service. The concrete storage type stays generic;
//! the `+ Send` RPITIT declarations prove every operation future `Send`.

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, ConsoleIdentity, DashboardView, HistoryPage, Period, RequestFilters,
    TokenCreation, TokenRow,
};
use ocp_edge_api::{AdminHandler, AdminRequest, AdminResponse, ProxyError};
use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, UsageReportRequest, UsageReportResponse, ValidateRequest,
    ValidateResponse,
};
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};

use crate::core::{
    AccountCore, provision_member, report_record, resolve_member, sync_round, validate_now,
};
use crate::error::AccountError;
use crate::ops::AccountOperations;

impl<S> AccountOperations for AccountCore<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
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

    async fn sync(&self, request: PoolSyncRequest) -> Result<PoolSyncResponse, AccountError> {
        sync_round(self, &request).await
    }

    async fn admin(&self, request: AdminRequest) -> Result<AdminResponse, ProxyError> {
        AdminHandler::handle(self.admin.as_ref(), request).await
    }

    async fn resolve_identity(&self, user_id: String) -> Result<ConsoleIdentity, ConsoleError> {
        resolve_member(self, &user_id).await
    }

    async fn provision(
        &self,
        user_id: String,
        subject: String,
        email: String,
        display_name: String,
        org_role: Option<String>,
    ) -> Result<(), ConsoleError> {
        provision_member(
            self,
            &user_id,
            &subject,
            &email,
            &display_name,
            org_role.as_deref(),
        )
        .await
    }

    async fn dashboard(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<DashboardView, ConsoleError> {
        self.usecases.member_dashboard(&identity, period).await
    }

    async fn list_tokens(&self, identity: ConsoleIdentity) -> Result<Vec<TokenRow>, ConsoleError> {
        self.usecases.list_tokens(&identity).await
    }

    async fn create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        self.usecases.create_token(&identity, name).await
    }

    async fn revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.usecases.revoke_token(&identity, &token).await
    }

    async fn history(
        &self,
        identity: ConsoleIdentity,
        filters: RequestFilters,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        self.usecases
            .request_history(&identity, &filters, cursor.as_deref(), limit)
            .await
    }

    async fn members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminMemberRow>, ConsoleError> {
        self.usecases.admin_members_list(&identity).await
    }

    async fn member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
    ) -> Result<AdminMemberView, ConsoleError> {
        self.usecases.admin_member(&identity, &user).await
    }

    async fn fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<AdminFleetView, ConsoleError> {
        self.usecases.admin_fleet(&identity, period).await
    }

    async fn teams_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminTeamRow>, ConsoleError> {
        self.usecases.admin_teams_list(&identity).await
    }

    async fn team_detail(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> Result<Option<AdminTeamView>, ConsoleError> {
        self.usecases.admin_team_detail(&identity, &team).await
    }

    async fn admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.usecases
            .admin_revoke_token(&identity, &user, &token)
            .await
    }

    async fn set_private_policy(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        self.usecases
            .set_private_policy(&identity, &user, policy)
            .await
    }

    async fn create_team(
        &self,
        identity: ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<TeamId, ConsoleError> {
        self.usecases.create_team(&identity, name, policy).await
    }

    async fn add_team_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.usecases.add_team_member(&identity, &team, &user).await
    }

    async fn remove_team_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.usecases
            .remove_team_member(&identity, &team, &user)
            .await
    }

    async fn pool_view(&self, identity: ConsoleIdentity) -> Result<AdminPoolView, ConsoleError> {
        self.usecases.admin_pool(&identity).await
    }

    async fn add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> Result<(), ConsoleError> {
        self.usecases.add_pool_key(&identity, &secret).await
    }

    async fn set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases
            .set_pool_key_enabled(&identity, &key, enabled)
            .await
    }
}
