//! [`ConsoleOperations`] implementation over the in-process [`ConsoleWeb`].
//!
//! Every method delegates to the reused console use cases or the identity
//! adapter. The storage, upstream, and identity types stay generic; the
//! `+ Send` RPITIT declarations prove every operation future `Send`.

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    BrowserRequest, CompletedSignIn, ConsoleError, ConsoleIdentity, DashboardView, HistoryPage,
    IdentityDirectory, Period, RejectedSession, RequestFilters, RequestRow, SessionToken,
    SessionVerdict, SessionVerifier, SignInStep, TokenCreation, TokenRow, TokenUsageView,
};
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore,
};
use ocp_upstream_contract::UpstreamClient;

use crate::ConsoleWeb;
use crate::ops::ConsoleOperations;

impl<S, U, V> ConsoleOperations for ConsoleWeb<S, U, V>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + AliasStore
        + TimeSeriesStore
        + Send
        + Sync
        + 'static,
    U: UpstreamClient + Send + Sync + 'static,
    V: SessionVerifier + IdentityDirectory + Send + Sync + 'static,
{
    async fn verify(&self, token: SessionToken) -> Result<SessionVerdict, ConsoleError> {
        SessionVerifier::verify(self.identity(), &token).await
    }

    fn session_token(&self, request: &BrowserRequest) -> Option<SessionToken> {
        self.identity().session_token(request)
    }

    async fn complete_sign_in(
        &self,
        request: &BrowserRequest,
    ) -> Option<Result<CompletedSignIn, ConsoleError>> {
        self.identity().complete_sign_in(request).await
    }

    fn next_sign_in_step(
        &self,
        request: &BrowserRequest,
        rejected: Option<RejectedSession>,
    ) -> SignInStep {
        self.identity().next_sign_in_step(request, rejected)
    }

    fn session_cookie_names(&self) -> &'static [&'static str] {
        self.identity().session_cookie_names()
    }

    async fn provision(&self, identity: ConsoleIdentity) -> Result<ConsoleIdentity, ConsoleError> {
        let member = ocp_console_usecases::provision_member(
            self.usecases().storage(),
            self.identity(),
            self.bootstrap_admin_emails(),
            &identity,
        )
        .await?;
        if !member.enabled() {
            return Err(ConsoleError::Unauthenticated);
        }
        Ok(ConsoleIdentity::new(
            identity.user_id().clone(),
            member.role(),
            identity.session_id().to_owned(),
        )
        .with_email(identity.email().map(str::to_owned))
        .with_org_role(identity.org_role().map(str::to_owned)))
    }

    async fn revoke_session(&self, session_id: String) -> Result<(), ConsoleError> {
        IdentityDirectory::revoke_session(self.identity(), &session_id).await
    }

    async fn dashboard(
        &self,
        identity: ConsoleIdentity,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<DashboardView, ConsoleError> {
        self.usecases()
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
        self.usecases()
            .token_usage(&identity, &token, period, model_filter)
            .await
    }

    async fn list_tokens(&self, identity: ConsoleIdentity) -> Result<Vec<TokenRow>, ConsoleError> {
        self.usecases().list_tokens(&identity).await
    }

    async fn create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        self.usecases().create_token(&identity, name).await
    }

    async fn revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.usecases().revoke_token(&identity, &token).await
    }

    async fn regenerate_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<TokenCreation, ConsoleError> {
        self.usecases().regenerate_token(&identity, &token).await
    }

    async fn admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.usecases()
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
        self.usecases()
            .request_history(&identity, &filters, cursor.as_deref(), limit)
            .await
    }

    async fn request_by_id(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> Result<Option<RequestRow>, ConsoleError> {
        self.usecases().request_by_id(&identity, &id).await
    }

    async fn fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<AdminFleetView, ConsoleError> {
        self.usecases().admin_fleet(&identity, period).await
    }

    async fn member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<AdminMemberView, ConsoleError> {
        self.usecases()
            .admin_member(&identity, &user, period, model_filter)
            .await
    }

    async fn set_private_policy(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_private_policy(&identity, &user, policy)
            .await
    }

    async fn create_team(
        &self,
        identity: ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<TeamId, ConsoleError> {
        self.usecases().create_team(&identity, name, policy).await
    }

    async fn update_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .update_team(&identity, &team, name, policy)
            .await
    }

    async fn delete_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> Result<(), ConsoleError> {
        self.usecases().delete_team(&identity, &team).await
    }

    async fn add_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .add_team_member(&identity, &team, &user)
            .await
    }

    async fn remove_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .remove_team_member(&identity, &team, &user)
            .await
    }

    async fn members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminMemberRow>, ConsoleError> {
        self.usecases().admin_members_list(&identity).await
    }

    async fn teams_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminTeamRow>, ConsoleError> {
        self.usecases().admin_teams_list(&identity).await
    }

    async fn team_detail(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<Option<AdminTeamView>, ConsoleError> {
        self.usecases()
            .admin_team_detail(&identity, &team, period, model_filter)
            .await
    }

    async fn pool_view(&self, identity: ConsoleIdentity) -> Result<AdminPoolView, ConsoleError> {
        self.usecases().admin_pool(&identity).await
    }

    fn provider_definitions(&self) -> Vec<ocp_upstream_contract::ProviderDefinition> {
        self.usecases().provider_definitions()
    }

    async fn add_provider_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
        provider: String,
        config: String,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .add_provider_key(&identity, &secret, &provider, &config)
            .await
    }

    async fn add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> Result<(), ConsoleError> {
        self.usecases().add_pool_key(&identity, &secret).await
    }

    async fn set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_pool_key_enabled(&identity, &key, enabled)
            .await
    }

    async fn set_pool_key_free_models_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_pool_key_free_models_enabled(&identity, &key, enabled)
            .await
    }

    async fn set_member_role(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        role: ocp_kernel_accounts::Role,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_member_role(&identity, &user, role)
            .await
    }

    async fn set_member_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_member_enabled(&identity, &user, enabled)
            .await
    }

    async fn set_member_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_member_trace_enabled(&identity, &user, enabled)
            .await
    }

    async fn set_token_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_token_trace_enabled(&identity, &token, enabled)
            .await
    }

    async fn set_pool_key_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .set_pool_key_trace_enabled(&identity, &key, enabled)
            .await
    }

    async fn delete_pool_key(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.usecases().delete_pool_key(&identity, &key).await
    }

    async fn pool_key_meter_refresh(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> Result<(), ConsoleError> {
        self.usecases()
            .admin_request_meter_refresh(&identity, &key)
            .await
    }

    async fn pool_key_usage(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        period: Period,
        model: Option<String>,
    ) -> Result<ocp_console_usecases::PoolKeyUsageView, ConsoleError> {
        // One storage object backs both ports in every shipped wiring; the
        // usecase still depends on each port explicitly.
        self.usecases()
            .admin_pool_key_usage(&identity, &key, period, model, self.usecases().storage())
            .await
    }

    fn now_unix(&self) -> u64 {
        self.usecases().now_unix()
    }
}
