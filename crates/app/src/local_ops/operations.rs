//! `ConsoleOperations` implementation over [`LocalConsole`].
//!
//! Alias operations implement the separate `ConsoleAliasOperations` capability
//! in `aliases.rs`; the remaining areas delegate to helper impls in sibling
//! modules so this one trait impl stays inside the file budget.

use super::LocalConsole;
use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, ConsoleIdentity, DashboardView, HistoryPage, IdentityDirectory, Period,
    RequestFilters, RequestRow, SessionToken, SessionVerdict, SessionVerifier, TokenCreation,
    TokenRow, TokenUsageView,
};
use ocp_console_web::ConsoleOperations;
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore,
};

impl<S, V> ConsoleOperations for LocalConsole<S, V>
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
    async fn verify(&self, token: SessionToken) -> Result<SessionVerdict, ConsoleError> {
        self.op_verify(token).await
    }

    async fn resolve_handshake(&self, token: String) -> Result<Vec<String>, ConsoleError> {
        self.op_resolve_handshake(token).await
    }

    async fn provision(&self, identity: ConsoleIdentity) -> Result<ConsoleIdentity, ConsoleError> {
        self.op_provision(identity).await
    }

    async fn revoke_session(&self, session_id: String) -> Result<(), ConsoleError> {
        self.op_revoke_session(session_id).await
    }

    async fn list_tokens(&self, identity: ConsoleIdentity) -> Result<Vec<TokenRow>, ConsoleError> {
        self.op_list_tokens(identity).await
    }

    async fn create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        self.op_create_token(identity, name).await
    }

    async fn revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.op_revoke_token(identity, token).await
    }

    async fn regenerate_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<TokenCreation, ConsoleError> {
        self.op_regenerate_token(identity, token).await
    }

    async fn admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.op_admin_revoke_token(identity, user, token).await
    }

    async fn dashboard(
        &self,
        identity: ConsoleIdentity,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<DashboardView, ConsoleError> {
        self.op_dashboard(identity, period, model_filter).await
    }

    async fn token_usage(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<TokenUsageView, ConsoleError> {
        self.op_token_usage(identity, token, period, model_filter)
            .await
    }

    async fn history(
        &self,
        identity: ConsoleIdentity,
        filters: RequestFilters,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        self.op_history(identity, filters, cursor, limit).await
    }

    async fn request_by_id(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<Option<RequestRow>, ConsoleError> {
        self.op_request_by_id(identity, id).await
    }

    async fn fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<AdminFleetView, ConsoleError> {
        self.op_fleet(identity, period).await
    }

    async fn member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<AdminMemberView, ConsoleError> {
        self.op_member_detail(identity, user, period, model_filter)
            .await
    }

    async fn set_private_policy(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        self.op_set_private_policy(identity, user, policy).await
    }

    async fn members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminMemberRow>, ConsoleError> {
        self.op_members_list(identity).await
    }

    async fn create_team(
        &self,
        identity: ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<TeamId, ConsoleError> {
        self.op_create_team(identity, name, policy).await
    }

    async fn update_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<(), ConsoleError> {
        self.op_update_team(identity, team, name, policy).await
    }

    async fn delete_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> Result<(), ConsoleError> {
        self.op_delete_team(identity, team).await
    }

    async fn add_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.op_add_member(identity, team, user).await
    }

    async fn remove_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.op_remove_member(identity, team, user).await
    }

    async fn teams_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminTeamRow>, ConsoleError> {
        self.op_teams_list(identity).await
    }

    async fn team_detail(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<Option<AdminTeamView>, ConsoleError> {
        self.op_team_detail(identity, team, period, model_filter)
            .await
    }

    async fn pool_view(&self, identity: ConsoleIdentity) -> Result<AdminPoolView, ConsoleError> {
        self.op_pool_view(identity).await
    }

    fn provider_definitions(&self) -> Vec<ocp_upstream_contract::ProviderDefinition> {
        self.op_provider_definitions()
    }

    async fn add_provider_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
        provider: String,
        config: String,
    ) -> Result<(), ConsoleError> {
        self.op_add_provider_key(identity, secret, provider, config)
            .await
    }

    async fn add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> Result<(), ConsoleError> {
        self.op_add_pool_key(identity, secret).await
    }

    async fn set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.op_set_pool_key_enabled(identity, key, enabled).await
    }

    async fn set_pool_key_free_models_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.op_set_pool_key_free_models_enabled(identity, key, enabled)
            .await
    }

    async fn set_member_role(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        role: ocp_kernel_accounts::Role,
    ) -> Result<(), ConsoleError> {
        self.op_set_member_role(identity, user, role).await
    }

    async fn set_member_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.op_set_member_enabled(identity, user, enabled).await
    }

    async fn set_member_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.op_set_member_trace_enabled(identity, user, enabled)
            .await
    }

    async fn set_token_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.op_set_token_trace_enabled(identity, token, enabled)
            .await
    }

    async fn set_pool_key_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.op_set_pool_key_trace_enabled(identity, key, enabled)
            .await
    }

    async fn delete_pool_key(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.op_delete_pool_key(identity, key).await
    }

    async fn pool_key_usage(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        period: Period,
        model: Option<String>,
    ) -> Result<ocp_console_usecases::PoolKeyUsageView, ConsoleError> {
        self.op_pool_key_usage(identity, key, period, model).await
    }

    async fn pool_key_meter_refresh(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.op_pool_key_meter_refresh(identity, key).await
    }

    fn now_unix(&self) -> u64 {
        (self.account.clock)()
    }
}
