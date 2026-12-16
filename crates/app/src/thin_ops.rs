//! Thin `ConsoleOps` backed by the account service internal API.
//!
//! The three-service console binary holds no storage adapter and no business
//! logic: identity verification stays local (Clerk JWT or dev-mode are
//! provider concerns, not business state), and every business read crosses
//! `/internal/console/` through [`ConsoleClient`]. Wave-4 scope per the
//! rollout plan: member read paths, token mutations, login flows, and the
//! admin read paths are thin. Still deferred — the closures return
//! `ConsoleError::Backend` and the screens degrade to an error page:
//!
//! - admin mutations (member token revocation, policy edits, team
//!   management) — no `/internal/console/` endpoints exist for them yet;
//! - the admin key-pool screen — pool assembly from last-known sync state is
//!   unfinished server-side (see the account service `console.rs` module
//!   docs) and its endpoints do not exist.
//!
//! First-sign-in provisioning crosses `POST /internal/console/provision`
//! first with claim-derived identity and the verified organization-role
//! claim. The provider directory lookup happens only when the account
//! service reports that those claims cannot provision a new member; existing
//! members therefore cost no directory call. Role resolution and refresh are
//! server-side.

use std::sync::Arc;

use ocp_console_usecases::{ConsoleError, IdentityProfile, SessionToken, SessionVerdict};
use ocp_console_web::ConsoleOps;
use ocp_internal_client::ConsoleClient;

use crate::system::now_unix_seconds;

/// Type-erased identity verification closure; built per auth mode where the
/// concrete verifier type is known.
pub type VerifyFn = Arc<dyn Fn(SessionToken) -> VerifyFuture + Send + Sync>;
/// Boxed future of one verification.
pub type VerifyFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<SessionVerdict, ConsoleError>> + Send>,
>;
/// Type-erased directory profile lookup.
pub type ProfileFn = Arc<dyn Fn(String) -> ProfileFuture + Send + Sync>;
/// Boxed future of one profile lookup.
pub type ProfileFuture = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<IdentityProfile, ConsoleError>> + Send>,
>;
/// Type-erased session revocation.
pub type RevokeFn = Arc<dyn Fn(String) -> RevokeFuture + Send + Sync>;
/// Boxed future of one revocation.
pub type RevokeFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ConsoleError>> + Send>>;

/// Identity adapter bundle: verification, profile lookup, and sign-out.
pub struct ThinIdentity {
    /// Verifies one session token against the provider.
    pub verify: VerifyFn,
    /// Looks up the provisioning profile of one verified subject.
    pub profile: ProfileFn,
    /// Revokes one provider session at sign-out.
    pub revoke: RevokeFn,
}

/// Builds the erased console operations over the internal console client.
///
/// Every closure captures only the client and the identity bundle — no
/// storage, no use-case service — so the console process stays a pure
/// rendering and transport layer.
pub fn thin_console_ops(client: ConsoleClient, identity: ThinIdentity) -> ConsoleOps {
    ConsoleOps {
        verify: {
            let verify = Arc::clone(&identity.verify);
            Arc::new(move |token| {
                let verify = Arc::clone(&verify);
                Box::pin(async move { (verify)(token).await })
            })
        },
        provision: {
            let client = client.clone();
            let profile = Arc::clone(&identity.profile);
            Arc::new(move |identity| {
                let client = client.clone();
                let profile = Arc::clone(&profile);
                Box::pin(async move {
                    let user = identity.user_id().clone();
                    let org_role = identity.org_role().map(str::to_owned);
                    // Cheap path first: the account service returns before
                    // validating profile shape when the member already exists,
                    // so existing members cost no Clerk directory call. A
                    // verified email claim is sufficient for a new member too;
                    // display name falls back to it per `01-identity.md`.
                    let email = identity.email().unwrap_or("");
                    let first = client
                        .provision(&user, user.as_str(), email, email, org_role.as_deref())
                        .await;
                    match first {
                        Ok(()) => Ok(()),
                        Err(ConsoleError::InvalidInput) => {
                            let profile_data = (profile)(user.as_str().to_owned()).await?;
                            client
                                .provision(
                                    &user,
                                    profile_data.subject(),
                                    profile_data.email(),
                                    profile_data.display_name(),
                                    org_role.as_deref(),
                                )
                                .await
                        }
                        Err(error) => Err(error),
                    }
                })
            })
        },
        revoke_session: {
            let revoke = Arc::clone(&identity.revoke);
            Arc::new(move |session_id| {
                let revoke = Arc::clone(&revoke);
                Box::pin(async move { (revoke)(session_id).await })
            })
        },
        dashboard: {
            let client = client.clone();
            Arc::new(move |(identity, period)| {
                let client = client.clone();
                Box::pin(async move { client.dashboard(identity.user_id(), period).await })
            })
        },
        list_tokens: {
            let client = client.clone();
            Arc::new(move |identity| {
                let client = client.clone();
                Box::pin(async move { client.list_tokens(identity.user_id()).await })
            })
        },
        create_token: {
            let client = client.clone();
            Arc::new(move |(identity, name)| {
                let client = client.clone();
                Box::pin(async move { client.create_token(identity.user_id(), &name).await })
            })
        },
        revoke_token: {
            let client = client.clone();
            Arc::new(move |(identity, token)| {
                let client = client.clone();
                Box::pin(async move { client.revoke_token(identity.user_id(), &token).await })
            })
        },
        admin_revoke_token: Arc::new(move |_args| {
            Box::pin(async move { Err(ConsoleError::Backend) })
        }),
        history: {
            let client = client.clone();
            Arc::new(move |(identity, filters, cursor, limit)| {
                let client = client.clone();
                Box::pin(async move {
                    client
                        .requests(identity.user_id(), &filters, cursor.as_deref(), limit)
                        .await
                })
            })
        },
        fleet: {
            let client = client.clone();
            Arc::new(move |(identity, period)| {
                let client = client.clone();
                Box::pin(async move { client.admin_fleet(identity.user_id(), period).await })
            })
        },
        member_detail: {
            let client = client.clone();
            Arc::new(move |(identity, user)| {
                let client = client.clone();
                Box::pin(async move { client.admin_member(identity.user_id(), &user).await })
            })
        },
        set_private_policy: Arc::new(move |_args| {
            Box::pin(async move { Err(ConsoleError::Backend) })
        }),
        create_team: Arc::new(move |_args| Box::pin(async move { Err(ConsoleError::Backend) })),
        add_member: Arc::new(move |_args| Box::pin(async move { Err(ConsoleError::Backend) })),
        remove_member: Arc::new(move |_args| Box::pin(async move { Err(ConsoleError::Backend) })),
        members_list: {
            let client = client.clone();
            Arc::new(move |identity| {
                let client = client.clone();
                Box::pin(async move { client.admin_members(identity.user_id()).await })
            })
        },
        teams_list: {
            let client = client.clone();
            Arc::new(move |identity| {
                let client = client.clone();
                Box::pin(async move { client.admin_teams(identity.user_id()).await })
            })
        },
        team_detail: {
            let client = client.clone();
            Arc::new(move |(identity, team)| {
                let client = client.clone();
                Box::pin(async move { client.admin_team(identity.user_id(), &team).await })
            })
        },
        pool_view: Arc::new(move |_args| Box::pin(async move { Err(ConsoleError::Backend) })),
        add_pool_key: Arc::new(move |_args| Box::pin(async move { Err(ConsoleError::Backend) })),
        set_pool_key_enabled: Arc::new(move |_args| {
            Box::pin(async move { Err(ConsoleError::Backend) })
        }),
        now_unix: Arc::new(now_unix_seconds),
    }
}

#[cfg(test)]
mod tests;
