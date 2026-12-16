//! Type-erased account-service operations consumed by the axum handlers.
//!
//! `async fn` in trait futures are not provably `Send` in generic library
//! code, so handlers are non-generic over this erased closure surface — the
//! same pattern as `console/web`'s `ops.rs` and `edge/http`'s
//! `erase_inference!`. Composition roots call [`crate::erase_account!`] with
//! a concrete [`crate::AccountCore`]; the macro expands at the call site
//! where every type is concrete and `Send` is provable.

use std::pin::Pin;
use std::sync::Arc;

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

/// Boxed sendable future type used across the erased surface.
pub type OpFuture<T> = Pin<Box<dyn std::future::Future<Output = T> + Send>>;

macro_rules! op {
    ($name:ident, $args:ty, $out:ty) => {
        /// One erased operation closure.
        pub type $name = Arc<dyn Fn($args) -> OpFuture<$out> + Send + Sync>;
    };
}

op!(
    ValidateOp,
    ValidateRequest,
    Result<ValidateResponse, AccountError>
);
op!(
    ReportOp,
    UsageReportRequest,
    Result<UsageReportResponse, AccountError>
);
op!(
    SyncOp,
    PoolSyncRequest,
    Result<PoolSyncResponse, AccountError>
);
op!(AdminOp, AdminRequest, Result<AdminResponse, ProxyError>);
op!(ResolveIdentityOp, String, Result<ConsoleIdentity, ConsoleError>);
op!(
    ProvisionOp,
    (String, String, String, String, Option<String>),
    Result<(), ConsoleError>
);
op!(
    DashboardOp,
    (ConsoleIdentity, Period),
    Result<DashboardView, ConsoleError>
);
op!(
    ListTokensOp,
    ConsoleIdentity,
    Result<Vec<TokenRow>, ConsoleError>
);
op!(
    CreateTokenOp,
    (ConsoleIdentity, TokenName),
    Result<TokenCreation, ConsoleError>
);
op!(
    RevokeTokenOp,
    (ConsoleIdentity, DownstreamKeyId),
    Result<(), ConsoleError>
);
op!(
    HistoryOp,
    (ConsoleIdentity, RequestFilters, Option<String>, usize),
    Result<HistoryPage, ConsoleError>
);
op!(
    MembersListOp,
    ConsoleIdentity,
    Result<Vec<AdminMemberRow>, ConsoleError>
);
op!(
    MemberDetailOp,
    (ConsoleIdentity, UserId),
    Result<AdminMemberView, ConsoleError>
);
op!(
    FleetOp,
    (ConsoleIdentity, Period),
    Result<AdminFleetView, ConsoleError>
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
op!(
    AdminRevokeTokenOp,
    (ConsoleIdentity, UserId, DownstreamKeyId),
    Result<(), ConsoleError>
);
op!(
    SetPrivatePolicyOp,
    (ConsoleIdentity, UserId, Option<QuotaPolicy>),
    Result<(), ConsoleError>
);
op!(
    CreateTeamOp,
    (ConsoleIdentity, String, QuotaPolicy),
    Result<TeamId, ConsoleError>
);
op!(
    TeamMembershipOp,
    (ConsoleIdentity, TeamId, UserId),
    Result<(), ConsoleError>
);
op!(
    PoolViewOp,
    ConsoleIdentity,
    Result<AdminPoolView, ConsoleError>
);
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

/// Object-safe account-service operations: one erased closure per endpoint.
pub struct AccountOps {
    /// Validates one downstream key hash and computes the quota verdict.
    pub validate: ValidateOp,
    /// Ingests one usage report idempotently.
    pub report: ReportOp,
    /// Applies one pool-sync round.
    pub sync: SyncOp,
    /// Handles one machine admin request.
    pub admin: AdminOp,
    /// Resolves the trusted member header into a verified identity.
    pub resolve_identity: ResolveIdentityOp,
    /// Provisions one member at first sign-in; `(user_id, subject, email,
    /// display_name, verified_org_role)`.
    pub provision: ProvisionOp,
    /// Builds the member dashboard.
    pub dashboard: DashboardOp,
    /// Lists member token rows.
    pub list_tokens: ListTokensOp,
    /// Creates one token, returning plaintext once.
    pub create_token: CreateTokenOp,
    /// Revokes one owned token.
    pub revoke_token: RevokeTokenOp,
    /// Reads one request-history page.
    pub history: HistoryOp,
    /// Lists members for the admin members page.
    pub members_list: MembersListOp,
    /// Builds the admin member drill-down.
    pub member_detail: MemberDetailOp,
    /// Builds the admin fleet view.
    pub fleet: FleetOp,
    /// Lists teams for the admin teams page.
    pub teams_list: TeamsListOp,
    /// Builds the admin team detail view.
    pub team_detail: TeamDetailOp,
    /// Revokes one token of any member; admin only.
    pub admin_revoke_token: AdminRevokeTokenOp,
    /// Replaces a member's private quota policy; admin only.
    pub set_private_policy: SetPrivatePolicyOp,
    /// Creates one team; admin only.
    pub create_team: CreateTeamOp,
    /// Adds one member to a team; admin only.
    pub add_team_member: TeamMembershipOp,
    /// Removes one member from a team; admin only.
    pub remove_team_member: TeamMembershipOp,
    /// Builds the admin key-pool view from last-known sync state.
    pub pool_view: PoolViewOp,
    /// Stores one new upstream key; admin only. Propagates via sync.
    pub add_pool_key: AddPoolKeyOp,
    /// Applies operator enablement to one upstream key; admin only.
    pub set_pool_key_enabled: SetPoolKeyEnabledOp,
}

/// Builds the type-erased account operations from a concrete
/// `Arc<AccountCore>` in composition code.
///
/// ```ignore
/// let core = std::sync::Arc::new(core);
/// let ops = ocp_account::erase_account!(core);
/// ```
#[macro_export]
macro_rules! erase_account {
    ($core:expr) => {{
        let core = $core;
        $crate::AccountOps {
            validate: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |request| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { $crate::validate_now(&core, &request).await })
                })
            },
            report: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |request| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { $crate::report_record(&core, &request).await })
                })
            },
            sync: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |request| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { $crate::sync_round(&core, &request).await })
                })
            },
            admin: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |request| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move {
                        ::ocp_edge_api::AdminHandler::handle(&*core.admin, request).await
                    })
                })
            },
            resolve_identity: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |user_id| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { $crate::resolve_member(&core, &user_id).await })
                })
            },
            provision: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(user_id, subject, email, display_name, org_role)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move {
                        $crate::provision_member(
                            &core,
                            &user_id,
                            &subject,
                            &email,
                            &display_name,
                            org_role.as_deref(),
                        )
                        .await
                    })
                })
            },
            dashboard: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, period)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.member_dashboard(&identity, period).await })
                })
            },
            list_tokens: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |identity| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.list_tokens(&identity).await })
                })
            },
            create_token: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, name)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.create_token(&identity, name).await })
                })
            },
            revoke_token: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, token)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.revoke_token(&identity, &token).await })
                })
            },
            history: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, filters, cursor, limit)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move {
                        core.usecases
                            .request_history(&identity, &filters, cursor.as_deref(), limit)
                            .await
                    })
                })
            },
            members_list: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |identity| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.admin_members_list(&identity).await })
                })
            },
            member_detail: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, user)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.admin_member(&identity, &user).await })
                })
            },
            fleet: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, period)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.admin_fleet(&identity, period).await })
                })
            },
            teams_list: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |identity| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.admin_teams_list(&identity).await })
                })
            },
            team_detail: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, team)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.admin_team_detail(&identity, &team).await })
                })
            },
            admin_revoke_token: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, user, token)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move {
                        core.usecases
                            .admin_revoke_token(&identity, &user, &token)
                            .await
                    })
                })
            },
            set_private_policy: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, user, policy)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move {
                        core.usecases
                            .set_private_policy(&identity, &user, policy)
                            .await
                    })
                })
            },
            create_team: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, name, policy)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(
                        async move { core.usecases.create_team(&identity, name, policy).await },
                    )
                })
            },
            add_team_member: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, team, user)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(
                        async move { core.usecases.add_team_member(&identity, &team, &user).await },
                    )
                })
            },
            remove_team_member: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, team, user)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move {
                        core.usecases
                            .remove_team_member(&identity, &team, &user)
                            .await
                    })
                })
            },
            pool_view: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |identity| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.admin_pool(&identity).await })
                })
            },
            add_pool_key: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, secret)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move { core.usecases.add_pool_key(&identity, &secret).await })
                })
            },
            set_pool_key_enabled: {
                let core = ::std::sync::Arc::clone(&core);
                ::std::sync::Arc::new(move |(identity, key, enabled)| {
                    let core = ::std::sync::Arc::clone(&core);
                    Box::pin(async move {
                        core.usecases
                            .set_pool_key_enabled(&identity, &key, enabled)
                            .await
                    })
                })
            },
        }
    }};
}
