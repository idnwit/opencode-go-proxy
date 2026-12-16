//! Type-erased console operations used by the axum handlers.
//!
//! `async fn` in trait futures are not provably `Send` in generic library
//! code, so handlers are non-generic over this erased closure surface — the
//! same pattern as `edge/http`'s `erase_inference!`. Composition roots call
//! [`crate::erase_console!`] with a concrete `ConsoleWeb`; the macro expands
//! at the call site where every type is concrete and `Send` is provable.

use std::pin::Pin;
use std::sync::Arc;

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, ConsoleIdentity, DashboardView, HistoryPage, Period, RequestFilters,
    SessionToken, SessionVerdict, TokenCreation, TokenRow,
};
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;

/// Boxed sendable future type used across the erased surface.
pub type OpFuture<T> = Pin<Box<dyn std::future::Future<Output = T> + Send>>;

macro_rules! op {
    ($name:ident, $args:ty, $out:ty) => {
        /// One erased operation closure.
        pub type $name = Arc<dyn Fn($args) -> OpFuture<$out> + Send + Sync>;
    };
}

op!(VerifyOp, SessionToken, Result<SessionVerdict, ConsoleError>);
op!(ProvisionOp, ConsoleIdentity, Result<(), ConsoleError>);
op!(RevokeSessionOp, String, Result<(), ConsoleError>);
op!(DashboardOp, (ConsoleIdentity, Period), Result<DashboardView, ConsoleError>);
op!(
    ListTokensOp,
    ConsoleIdentity,
    Result<Vec<TokenRow>, ConsoleError>
);
op!(CreateTokenOp, (ConsoleIdentity, TokenName), Result<TokenCreation, ConsoleError>);
op!(RevokeTokenOp, (ConsoleIdentity, DownstreamKeyId), Result<(), ConsoleError>);
op!(
    AdminRevokeTokenOp,
    (ConsoleIdentity, UserId, DownstreamKeyId),
    Result<(), ConsoleError>
);
op!(
    HistoryOp,
    (ConsoleIdentity, RequestFilters, Option<String>, usize),
    Result<HistoryPage, ConsoleError>
);
op!(FleetOp, (ConsoleIdentity, Period), Result<AdminFleetView, ConsoleError>);
op!(MemberDetailOp, (ConsoleIdentity, UserId), Result<AdminMemberView, ConsoleError>);
op!(
    SetPolicyOp,
    (ConsoleIdentity, UserId, Option<QuotaPolicy>),
    Result<(), ConsoleError>
);
op!(CreateTeamOp, (ConsoleIdentity, String, QuotaPolicy), Result<TeamId, ConsoleError>);
op!(MemberTeamsOp, (ConsoleIdentity, TeamId, UserId), Result<(), ConsoleError>);
op!(
    MembersListOp,
    ConsoleIdentity,
    Result<Vec<AdminMemberRow>, ConsoleError>
);
op!(
    TeamsListOp,
    ConsoleIdentity,
    Result<Vec<AdminTeamRow>, ConsoleError>
);
op!(
    TeamDetailOp,
    (ConsoleIdentity, TeamId),
    Result<Option<AdminTeamView>, ConsoleError>
);
op!(PoolViewOp, ConsoleIdentity, Result<AdminPoolView, ConsoleError>);
op!(
    AddPoolKeyOp,
    (ConsoleIdentity, String),
    Result<(), ConsoleError>
);
op!(
    SetPoolKeyEnabledOp,
    (ConsoleIdentity, KeyId, bool),
    Result<(), ConsoleError>
);

/// Object-safe console operations consumed by the HTTP transport: one erased
/// closure per use case plus the injected clock read.
pub struct ConsoleOps {
    /// Verifies one session token.
    pub verify: VerifyOp,
    /// Provisions the local member for one verified identity.
    pub provision: ProvisionOp,
    /// Revokes one Clerk session during sign-out.
    pub revoke_session: RevokeSessionOp,
    /// Builds the member dashboard.
    pub dashboard: DashboardOp,
    /// Lists member token rows.
    pub list_tokens: ListTokensOp,
    /// Creates one token, returning plaintext once.
    pub create_token: CreateTokenOp,
    /// Revokes one owned token.
    pub revoke_token: RevokeTokenOp,
    /// Revokes one token of any member; admin only.
    pub admin_revoke_token: AdminRevokeTokenOp,
    /// Reads one history page.
    pub history: HistoryOp,
    /// Builds the admin fleet view.
    pub fleet: FleetOp,
    /// Builds the admin member drill-down.
    pub member_detail: MemberDetailOp,
    /// Replaces a member's private policy.
    pub set_private_policy: SetPolicyOp,
    /// Creates one team.
    pub create_team: CreateTeamOp,
    /// Adds or removes one team membership.
    pub add_member: MemberTeamsOp,
    /// Removes one team membership.
    pub remove_member: MemberTeamsOp,
    /// Lists members for the admin members page.
    pub members_list: MembersListOp,
    /// Lists teams for the admin teams page.
    pub teams_list: TeamsListOp,
    /// Builds the admin team detail view.
    pub team_detail: TeamDetailOp,
    /// Builds the admin key-pool view.
    pub pool_view: PoolViewOp,
    /// Adds one upstream key at runtime; admin only.
    pub add_pool_key: AddPoolKeyOp,
    /// Enables or disables one upstream key; admin only.
    pub set_pool_key_enabled: SetPoolKeyEnabledOp,
    /// Reads the injected clock in unix seconds.
    pub now_unix: Arc<dyn Fn() -> u64 + Send + Sync>,
}

/// Builds the type-erased console operations from a concrete `Arc<ConsoleWeb>`
/// in composition code.
///
/// ```ignore
/// let web = std::sync::Arc::new(console_web);
/// let ops = ocp_console_web::erase_console!(web);
/// ```
#[macro_export]
macro_rules! erase_console {
    ($web:expr) => {{
        let web = $web;
        $crate::ConsoleOps {
            verify: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |token| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        ::ocp_console_usecases::SessionVerifier::verify(web.identity(), &token)
                            .await
                    })
                })
            },
            provision: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |identity| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        ::ocp_console_usecases::provision_member(
                            web.usecases().storage(),
                            web.identity(),
                            &identity,
                        )
                        .await?;
                        Ok(())
                    })
                })
            },
            revoke_session: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |session_id| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        ::ocp_console_usecases::IdentityDirectory::revoke_session(
                            web.identity(),
                            &session_id,
                        )
                        .await
                    })
                })
            },
            dashboard: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, period)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(
                        async move { web.usecases().member_dashboard(&identity, period).await },
                    )
                })
            },
            list_tokens: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |identity| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().list_tokens(&identity).await })
                })
            },
            create_token: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, name)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().create_token(&identity, name).await })
                })
            },
            revoke_token: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, token)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().revoke_token(&identity, &token).await })
                })
            },
            admin_revoke_token: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, user, token)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        web.usecases()
                            .admin_revoke_token(&identity, &user, &token)
                            .await
                    })
                })
            },
            history: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, filters, cursor, limit)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        web.usecases()
                            .request_history(&identity, &filters, cursor.as_deref(), limit)
                            .await
                    })
                })
            },
            fleet: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, period)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().admin_fleet(&identity, period).await })
                })
            },
            member_detail: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, user)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().admin_member(&identity, &user).await })
                })
            },
            set_private_policy: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, user, policy)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        web.usecases()
                            .set_private_policy(&identity, &user, policy)
                            .await
                    })
                })
            },
            create_team: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, name, policy)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(
                        async move { web.usecases().create_team(&identity, name, policy).await },
                    )
                })
            },
            add_member: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, team, user)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        web.usecases()
                            .add_team_member(&identity, &team, &user)
                            .await
                    })
                })
            },
            remove_member: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, team, user)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        web.usecases()
                            .remove_team_member(&identity, &team, &user)
                            .await
                    })
                })
            },
            members_list: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |identity| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().admin_members_list(&identity).await })
                })
            },
            teams_list: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |identity| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().admin_teams_list(&identity).await })
                })
            },
            team_detail: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, team)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(
                        async move { web.usecases().admin_team_detail(&identity, &team).await },
                    )
                })
            },
            pool_view: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |identity| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().admin_pool(&identity).await })
                })
            },
            add_pool_key: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, secret)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move { web.usecases().add_pool_key(&identity, &secret).await })
                })
            },
            set_pool_key_enabled: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move |(identity, key, enabled)| {
                    let web = ::std::sync::Arc::clone(&web);
                    Box::pin(async move {
                        web.usecases()
                            .set_pool_key_enabled(&identity, &key, enabled)
                            .await
                    })
                })
            },
            now_unix: {
                let web = ::std::sync::Arc::clone(&web);
                ::std::sync::Arc::new(move || web.usecases().now_unix())
            },
        }
    }};
}
