//! Static account-service operation port consumed by the axum handlers.
//!
//! Each operation is a `+ Send` RPITIT method: generic transport code can
//! require `Send` without collapsing concrete services into boxed closures.
//! [`crate::AccountCore`] implements this port over the selected storage
//! adapter; composition roots pass the concrete `Arc<AccountCore<_>>` to
//! [`crate::account_router`].

use std::future::Future;

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, ConsoleIdentity, DashboardView, HistoryPage, Period, RequestFilters,
    TokenCreation, TokenRow,
};
use ocp_edge_api::{AdminRequest, AdminResponse, ProxyError};
use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, UsageReportRequest, UsageReportResponse, ValidateRequest,
    ValidateResponse,
};
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;

use crate::error::AccountError;

/// Account-service operations exposed to the HTTP transport.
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

    /// Applies one pool-sync round.
    fn sync(
        &self,
        request: PoolSyncRequest,
    ) -> impl Future<Output = Result<PoolSyncResponse, AccountError>> + Send;

    /// Handles one machine admin request.
    fn admin(
        &self,
        request: AdminRequest,
    ) -> impl Future<Output = Result<AdminResponse, ProxyError>> + Send;

    /// Resolves the trusted member header into a verified identity.
    fn resolve_identity(
        &self,
        user_id: String,
    ) -> impl Future<Output = Result<ConsoleIdentity, ConsoleError>> + Send;

    /// Provisions one member at first sign-in; `(user_id, subject, email,
    /// display_name, verified_org_role)`.
    fn provision(
        &self,
        user_id: String,
        subject: String,
        email: String,
        display_name: String,
        org_role: Option<String>,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Builds the member dashboard.
    fn dashboard(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> impl Future<Output = Result<DashboardView, ConsoleError>> + Send;

    /// Lists member token rows.
    fn list_tokens(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<Vec<TokenRow>, ConsoleError>> + Send;

    /// Creates one token, returning plaintext once.
    fn create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> impl Future<Output = Result<TokenCreation, ConsoleError>> + Send;

    /// Revokes one owned token.
    fn revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Reads one request-history page.
    fn history(
        &self,
        identity: ConsoleIdentity,
        filters: RequestFilters,
        cursor: Option<String>,
        limit: usize,
    ) -> impl Future<Output = Result<HistoryPage, ConsoleError>> + Send;

    /// Lists members for the admin members page.
    fn members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<Vec<AdminMemberRow>, ConsoleError>> + Send;

    /// Builds the admin member drill-down.
    fn member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
    ) -> impl Future<Output = Result<AdminMemberView, ConsoleError>> + Send;

    /// Builds the admin fleet view.
    fn fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> impl Future<Output = Result<AdminFleetView, ConsoleError>> + Send;

    /// Lists teams for the admin teams page.
    fn teams_list(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<Vec<AdminTeamRow>, ConsoleError>> + Send;

    /// Builds the admin team detail view.
    fn team_detail(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> impl Future<Output = Result<Option<AdminTeamView>, ConsoleError>> + Send;

    /// Revokes one token of any member; admin only.
    fn admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Replaces a member's private quota policy; admin only.
    fn set_private_policy(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        policy: Option<QuotaPolicy>,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Creates one team; admin only.
    fn create_team(
        &self,
        identity: ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> impl Future<Output = Result<TeamId, ConsoleError>> + Send;

    /// Adds one member to a team; admin only.
    fn add_team_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Removes one member from a team; admin only.
    fn remove_team_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Builds the admin key-pool view from last-known sync state.
    fn pool_view(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<AdminPoolView, ConsoleError>> + Send;

    /// Stores one new upstream key; admin only. Propagates via sync.
    fn add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Applies operator enablement to one upstream key; admin only.
    fn set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;
}
