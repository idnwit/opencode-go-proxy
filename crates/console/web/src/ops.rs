//! Static console-operation port consumed by the axum handlers.
//!
//! Each operation is a `+ Send` RPITIT method: generic transport code can
//! require `Send` without type-erasing the service into boxed closures.
//! [`crate::ConsoleWeb`] is the production implementation.

use std::future::Future;

use ocp_console_usecases::{
    AdminAliasView, AdminAliasesView, AdminFleetView, AdminMemberRow, AdminMemberView,
    AdminPoolView, AdminTeamRow, AdminTeamView, BrowserRequest, CompletedSignIn, ConsoleError,
    ConsoleIdentity, DashboardView, HistoryPage, Period, RejectedSession, RequestFilters,
    RequestRow, SessionToken, SessionVerdict, SignInStep, TokenCreation, TokenRow, TokenUsageView,
};
use ocp_kernel_accounts::{DownstreamKeyId, Role, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;

/// Model-alias operations consumed by the HTTP transport.
///
/// This capability trait is separate so its implementations can live in the
/// alias module without macro-expanded partial impls or delegation-only
/// forwarding blocks.
pub trait ConsoleAliasOperations: Send + Sync + 'static {
    /// Builds the admin model-alias list.
    fn aliases_view(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<AdminAliasesView, ConsoleError>> + Send;

    /// Builds one alias detail; `NotFound` when absent.
    fn alias_detail(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> impl Future<Output = Result<AdminAliasView, ConsoleError>> + Send;

    /// Returns every catalog or provider id the candidate alias id overlaps.
    fn alias_shadowed(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> impl Future<Output = Result<Vec<String>, ConsoleError>> + Send;

    /// Creates an alias draft.
    fn create_alias(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Adds one weighted target.
    fn add_alias_target(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
        weight: u32,
        native_stop: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Sets whether one target's upstream applies stop sequences.
    fn set_alias_target_native_stop(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
        native_stop: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Replaces one target's weight.
    fn set_alias_target_weight(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
        weight: u32,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Removes one target.
    fn remove_alias_target(
        &self,
        identity: ConsoleIdentity,
        id: String,
        provider: String,
        model: String,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Enables or disables one alias.
    fn set_alias_enabled(
        &self,
        identity: ConsoleIdentity,
        id: String,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Deletes one alias.
    fn delete_alias(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;
}

/// Console operations consumed by the HTTP transport.
pub trait ConsoleOperations: ConsoleAliasOperations {
    /// Verifies one session token.
    fn verify(
        &self,
        token: SessionToken,
    ) -> impl Future<Output = Result<SessionVerdict, ConsoleError>> + Send;

    /// Returns the session the browser presents.
    fn session_token(&self, request: &BrowserRequest) -> Option<SessionToken>;

    /// Verifies a returning sign-in callback; `None` when there is none.
    fn complete_sign_in(
        &self,
        request: &BrowserRequest,
    ) -> impl Future<Output = Option<Result<CompletedSignIn, ConsoleError>>> + Send;

    /// Decides where an unauthenticated browser goes next.
    fn next_sign_in_step(
        &self,
        request: &BrowserRequest,
        rejected: Option<RejectedSession>,
    ) -> SignInStep;

    /// Returns the names of every browser cookie sign-out must clear.
    fn session_cookie_names(&self) -> &'static [&'static str];

    /// Provisions or refreshes the local member for one verified identity and
    /// returns the effective identity with the role resolved from storage.
    fn provision(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<ConsoleIdentity, ConsoleError>> + Send;

    /// Revokes one provider session during sign-out.
    fn revoke_session(
        &self,
        session_id: String,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Builds the member dashboard.
    fn dashboard(
        &self,
        identity: ConsoleIdentity,
        period: Period,
        model_filter: Option<String>,
    ) -> impl Future<Output = Result<DashboardView, ConsoleError>> + Send;

    /// Builds the owner-scoped token usage detail view (`/tokens/{id}`).
    fn token_usage(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        period: Period,
        model_filter: Option<String>,
    ) -> impl Future<Output = Result<TokenUsageView, ConsoleError>> + Send;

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

    /// Regenerates one active owned token, returning replacement plaintext once.
    fn regenerate_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> impl Future<Output = Result<TokenCreation, ConsoleError>> + Send;

    /// Revokes one token of any member; admin only.
    fn admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Reads one history page.
    fn history(
        &self,
        identity: ConsoleIdentity,
        filters: RequestFilters,
        cursor: Option<String>,
        limit: usize,
    ) -> impl Future<Output = Result<HistoryPage, ConsoleError>> + Send;

    /// Reads one request by id for the detail drawer; `None` when absent or
    /// owned by another member.
    fn request_by_id(
        &self,
        identity: ConsoleIdentity,
        id: String,
    ) -> impl Future<Output = Result<Option<RequestRow>, ConsoleError>> + Send;

    /// Builds the admin fleet view.
    fn fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> impl Future<Output = Result<AdminFleetView, ConsoleError>> + Send;

    /// Builds the admin member drill-down.
    fn member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        period: Period,
        model_filter: Option<String>,
    ) -> impl Future<Output = Result<AdminMemberView, ConsoleError>> + Send;

    /// Replaces a member's private policy.
    fn set_private_policy(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        policy: Option<QuotaPolicy>,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Creates one team.
    fn create_team(
        &self,
        identity: ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> impl Future<Output = Result<TeamId, ConsoleError>> + Send;

    /// Updates a team's name and uniform per-member policy.
    fn update_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        name: String,
        policy: QuotaPolicy,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Deletes one team and cascades memberships.
    fn delete_team(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Adds one team membership.
    fn add_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Removes one team membership.
    fn remove_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Lists members for the admin members page.
    fn members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<Vec<AdminMemberRow>, ConsoleError>> + Send;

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
        period: Period,
        model_filter: Option<String>,
    ) -> impl Future<Output = Result<Option<AdminTeamView>, ConsoleError>> + Send;

    /// Builds the admin key-pool view.
    fn pool_view(
        &self,
        identity: ConsoleIdentity,
    ) -> impl Future<Output = Result<AdminPoolView, ConsoleError>> + Send;

    fn provider_definitions(&self) -> Vec<ocp_upstream_contract::ProviderDefinition> {
        Vec::new()
    }

    fn add_provider_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
        provider: String,
        config: String,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send {
        let _ = (identity, secret, provider, config);
        async { Err(ConsoleError::InvalidInput) }
    }

    /// Adds one upstream key at runtime; admin only.
    fn add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Enables or disables one upstream key; admin only.
    fn set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Enables or disables free-model routing for one upstream key; admin only.
    fn set_pool_key_free_models_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Sets one member's console role; admin only.
    fn set_member_role(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        role: Role,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Sets whether one member is enabled; admin only.
    fn set_member_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Toggles request-body tracing for one member; admin only.
    fn set_member_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Toggles request-body tracing for one downstream token; owner or admin.
    fn set_token_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Toggles request-body tracing for one upstream key; admin only.
    fn set_pool_key_trace_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Deletes one upstream key from the pool; admin only.
    fn delete_pool_key(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send;

    /// Builds the pool-key usage detail view (`/admin/pool/keys/{id}`); admin only.
    ///
    /// The default fails closed with `Backend`: implementors without a
    /// time-series store wired must not pretend the screen has no data.
    /// `ConsoleWeb` overrides this with the real ops-metric assembly.
    fn pool_key_usage(
        &self,
        _identity: ConsoleIdentity,
        _key: KeyId,
        _period: Period,
        _model: Option<String>,
    ) -> impl Future<Output = Result<ocp_console_usecases::PoolKeyUsageView, ConsoleError>> + Send
    {
        async { Err(ConsoleError::Backend) }
    }

    /// Records an operator meter-refresh request for one pool key; admin
    /// only. The default fails closed like every unimplemented mutation.
    fn pool_key_meter_refresh(
        &self,
        _identity: ConsoleIdentity,
        _key: KeyId,
    ) -> impl Future<Output = Result<(), ConsoleError>> + Send {
        async { Err(ConsoleError::Backend) }
    }

    /// Reads the injected clock in unix seconds.
    fn now_unix(&self) -> u64;
}
