//! In-process console operations backed by the account core.
//!
//! The combined console-service binary holds the identity adapter locally
//! (Clerk JWT or dev mode are provider concerns) and calls account core use
//! cases directly: there is no HTTP client or trusted member header between
//! the UI and its business state. Every authenticated request provisions or
//! refreshes the member in process and resolves the effective role from the
//! stored member record.

use std::sync::Arc;

use ocp_account::{AccountCore, provision_member, resolve_member};
use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, ConsoleIdentity, DashboardView, HistoryPage, IdentityDirectory, Period,
    RequestFilters, SessionToken, SessionVerdict, SessionVerifier, TokenCreation, TokenRow,
    TokenUsageView,
};
use ocp_console_web::ConsoleOperations;
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore};

/// Console operations over the in-process account core and identity adapter.
pub struct LocalConsole<S, V>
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
    account: Arc<AccountCore<S>>,
    identity: V,
}

impl<S, V> LocalConsole<S, V>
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
    /// Creates the local console operations over the account core.
    pub fn new(account: Arc<AccountCore<S>>, identity: V) -> Self {
        Self { account, identity }
    }
}

impl<S, V> ConsoleOperations for LocalConsole<S, V>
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
    V: SessionVerifier + IdentityDirectory + Send + Sync + 'static,
{
    async fn verify(&self, token: SessionToken) -> Result<SessionVerdict, ConsoleError> {
        SessionVerifier::verify(&self.identity, &token).await
    }

    async fn resolve_handshake(&self, token: String) -> Result<Vec<String>, ConsoleError> {
        SessionVerifier::resolve_handshake(&self.identity, &token).await
    }

    async fn provision(&self, identity: ConsoleIdentity) -> Result<ConsoleIdentity, ConsoleError> {
        let user = identity.user_id().clone();
        let org_role = identity.org_role().map(str::to_owned);
        // Cheap path first: an existing member returns before profile shape
        // is validated, so existing members cost no directory call. A
        // verified email claim is sufficient for a new member too; display
        // name falls back to it per `01-identity.md`.
        let email = identity.email().unwrap_or("");
        let first = provision_member(
            &self.account,
            user.as_str(),
            user.as_str(),
            email,
            email,
            org_role.as_deref(),
        )
        .await;
        match first {
            Ok(()) => {}
            Err(ConsoleError::InvalidInput) => {
                let profile = IdentityDirectory::profile(&self.identity, user.as_str()).await?;
                provision_member(
                    &self.account,
                    user.as_str(),
                    profile.subject(),
                    profile.email(),
                    profile.display_name(),
                    org_role.as_deref(),
                )
                .await?;
            }
            Err(error) => return Err(error),
        }
        let resolved = resolve_member(&self.account, user.as_str()).await?;
        Ok(
            ConsoleIdentity::new(user, resolved.role(), identity.session_id().to_owned())
                .with_email(identity.email().map(str::to_owned))
                .with_org_role(identity.org_role().map(str::to_owned)),
        )
    }

    async fn revoke_session(&self, session_id: String) -> Result<(), ConsoleError> {
        IdentityDirectory::revoke_session(&self.identity, &session_id).await
    }

    async fn dashboard(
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

    async fn token_usage(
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

    async fn list_tokens(&self, identity: ConsoleIdentity) -> Result<Vec<TokenRow>, ConsoleError> {
        self.account.usecases.list_tokens(&identity).await
    }

    async fn create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        self.account.usecases.create_token(&identity, name).await
    }

    async fn revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.revoke_token(&identity, &token).await
    }

    async fn regenerate_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<TokenCreation, ConsoleError> {
        self.account
            .usecases
            .regenerate_token(&identity, &token)
            .await
    }

    async fn admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .admin_revoke_token(&identity, &user, &token)
            .await
    }

    async fn history(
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

    async fn fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<AdminFleetView, ConsoleError> {
        self.account.usecases.admin_fleet(&identity, period).await
    }

    async fn member_detail(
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

    async fn set_private_policy(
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

    async fn create_team(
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

    async fn update_team(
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

    async fn delete_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.delete_team(&identity, &team).await
    }

    async fn add_member(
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

    async fn remove_member(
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

    async fn members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminMemberRow>, ConsoleError> {
        self.account.usecases.admin_members_list(&identity).await
    }

    async fn teams_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminTeamRow>, ConsoleError> {
        self.account.usecases.admin_teams_list(&identity).await
    }

    async fn team_detail(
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

    async fn pool_view(&self, identity: ConsoleIdentity) -> Result<AdminPoolView, ConsoleError> {
        self.account.usecases.admin_pool(&identity).await
    }

    fn provider_definitions(&self) -> Vec<ocp_upstream_contract::ProviderDefinition> {
        self.account.usecases.provider_definitions()
    }

    async fn add_provider_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
        provider: String,
        config: String,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .add_provider_key(&identity, &secret, &provider, &config)
            .await
    }

    async fn add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.add_pool_key(&identity, &secret).await
    }

    async fn set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_pool_key_enabled(&identity, &key, enabled)
            .await
    }

    async fn set_pool_key_free_models_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_pool_key_free_models_enabled(&identity, &key, enabled)
            .await
    }

    async fn set_member_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_member_trace_enabled(&identity, &user, enabled)
            .await
    }

    async fn set_token_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_token_trace_enabled(&identity, &token, enabled)
            .await
    }

    async fn set_pool_key_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .set_pool_key_trace_enabled(&identity, &key, enabled)
            .await
    }

    async fn delete_pool_key(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.account.usecases.delete_pool_key(&identity, &key).await
    }

    async fn pool_key_usage(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        period: Period,
        model: Option<String>,
    ) -> Result<ocp_console_usecases::PoolKeyUsageView, ConsoleError> {
        // The account core's one storage object backs both the key-pool and
        // time-series ports; the usecase still depends on each explicitly.
        self.account
            .usecases
            .admin_pool_key_usage(&identity, &key, period, model, &self.account.storage)
            .await
    }

    async fn pool_key_meter_refresh(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.account
            .usecases
            .admin_request_meter_refresh(&identity, &key)
            .await
    }

    fn now_unix(&self) -> u64 {
        (self.account.clock)()
    }
}

#[cfg(test)]
mod tests;
