//! `teams` area of the local console operations.

use super::LocalConsole;
use ocp_console_usecases::{
    AdminTeamRow, AdminTeamView, ConsoleError, ConsoleIdentity, IdentityDirectory, Period,
    SessionVerifier,
};
use ocp_kernel_accounts::{TeamId, UserId};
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
    pub(super) async fn op_create_team(
        &self,
        identity: ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<TeamId, ConsoleError> {
        self.account
            .usecases
            .create_team(&identity, name, policy)
            .await
    }

    pub(super) async fn op_update_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .update_team(&identity, &team, name, policy)
            .await
    }

    pub(super) async fn op_delete_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.delete_team(&identity, &team).await
    }

    pub(super) async fn op_add_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .add_team_member(&identity, &team, &user)
            .await
    }

    pub(super) async fn op_remove_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .remove_team_member(&identity, &team, &user)
            .await
    }

    pub(super) async fn op_teams_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminTeamRow>, ConsoleError> {
        self.account.usecases.admin_teams_list(&identity).await
    }

    pub(super) async fn op_team_detail(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<Option<AdminTeamView>, ConsoleError> {
        self.account
            .usecases
            .admin_team_detail(&identity, &team, period, model_filter)
            .await
    }
}
