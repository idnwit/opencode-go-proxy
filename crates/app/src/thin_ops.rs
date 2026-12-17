//! Thin console operations backed by the account service internal API.
//!
//! The three-service console binary holds no storage adapter and no business
//! logic: identity verification stays local (Clerk JWT or dev-mode are
//! provider concerns, not business state), and every business read crosses
//! `/internal/console/` through [`ConsoleClient`]. Wave-5 scope: every
//! console operation is thin — member reads and mutations, admin reads,
//! admin mutations (policy edits, team management, token revocation), and
//! the admin key-pool screen whose account-service side renders last-known
//! sync state (`AdminPoolView.last_known`).
//!
//! First-sign-in provisioning crosses `POST /internal/console/provision`
//! first with claim-derived identity and the verified organization-role
//! claim. The provider directory lookup happens only when the account
//! service reports that those claims cannot provision a new member; existing
//! members therefore cost no directory call. Role resolution and refresh are
//! server-side.

use ocp_console_usecases::{
    AdminFleetView, AdminMemberRow, AdminMemberView, AdminPoolView, AdminTeamRow, AdminTeamView,
    ConsoleError, ConsoleIdentity, DashboardView, HistoryPage, IdentityDirectory, Period,
    RequestFilters, SessionToken, SessionVerdict, SessionVerifier, TokenCreation, TokenRow,
};
use ocp_console_web::ConsoleOperations;
use ocp_internal_client::ConsoleClient;
use ocp_kernel_accounts::{DownstreamKeyId, TeamId, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;

use crate::system::now_unix_seconds;

/// Thin console service over the internal console client and a local
/// identity adapter. Both ports stay concrete: the operations trait futures
/// are statically dispatched and `Send`-checked.
pub struct ThinConsole<V> {
    client: ConsoleClient,
    identity: V,
}

impl<V> ThinConsole<V> {
    /// Creates the thin console service from the selected identity adapter.
    pub fn new(client: ConsoleClient, identity: V) -> Self {
        Self { client, identity }
    }
}

impl<V> ConsoleOperations for ThinConsole<V>
where
    V: SessionVerifier + IdentityDirectory + Send + Sync + 'static,
{
    async fn verify(&self, token: SessionToken) -> Result<SessionVerdict, ConsoleError> {
        SessionVerifier::verify(&self.identity, &token).await
    }

    async fn provision(&self, identity: ConsoleIdentity) -> Result<(), ConsoleError> {
        let user = identity.user_id().clone();
        let org_role = identity.org_role().map(str::to_owned);
        // Cheap path first: the account service returns before validating
        // profile shape when the member already exists, so existing members
        // cost no Clerk directory call. A verified email claim is sufficient
        // for a new member too; display name falls back to it per
        // `01-identity.md`.
        let email = identity.email().unwrap_or("");
        let first = self
            .client
            .provision(&user, user.as_str(), email, email, org_role.as_deref())
            .await;
        match first {
            Ok(()) => Ok(()),
            Err(ConsoleError::InvalidInput) => {
                let profile = IdentityDirectory::profile(&self.identity, user.as_str()).await?;
                self.client
                    .provision(
                        &user,
                        profile.subject(),
                        profile.email(),
                        profile.display_name(),
                        org_role.as_deref(),
                    )
                    .await
            }
            Err(error) => Err(error),
        }
    }

    async fn revoke_session(&self, session_id: String) -> Result<(), ConsoleError> {
        IdentityDirectory::revoke_session(&self.identity, &session_id).await
    }

    async fn dashboard(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<DashboardView, ConsoleError> {
        self.client.dashboard(identity.user_id(), period).await
    }

    async fn list_tokens(&self, identity: ConsoleIdentity) -> Result<Vec<TokenRow>, ConsoleError> {
        self.client.list_tokens(identity.user_id()).await
    }

    async fn create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        self.client.create_token(identity.user_id(), &name).await
    }

    async fn revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.client.revoke_token(identity.user_id(), &token).await
    }

    async fn admin_revoke_token(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        self.client
            .admin_revoke_token(identity.user_id(), &user, &token)
            .await
    }

    async fn history(
        &self,
        identity: ConsoleIdentity,
        filters: RequestFilters,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        self.client
            .requests(identity.user_id(), &filters, cursor.as_deref(), limit)
            .await
    }

    async fn fleet(
        &self,
        identity: ConsoleIdentity,
        period: Period,
    ) -> Result<AdminFleetView, ConsoleError> {
        self.client.admin_fleet(identity.user_id(), period).await
    }

    async fn member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
    ) -> Result<AdminMemberView, ConsoleError> {
        self.client.admin_member(identity.user_id(), &user).await
    }

    async fn set_private_policy(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), ConsoleError> {
        self.client
            .admin_set_private_policy(identity.user_id(), &user, policy.as_ref())
            .await
    }

    async fn create_team(
        &self,
        identity: ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<TeamId, ConsoleError> {
        self.client
            .admin_create_team(identity.user_id(), &name, &policy)
            .await
    }

    async fn add_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.client
            .admin_add_team_member(identity.user_id(), &team, &user)
            .await
    }

    async fn remove_member(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
        user: UserId,
    ) -> Result<(), ConsoleError> {
        self.client
            .admin_remove_team_member(identity.user_id(), &team, &user)
            .await
    }

    async fn members_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminMemberRow>, ConsoleError> {
        self.client.admin_members(identity.user_id()).await
    }

    async fn teams_list(
        &self,
        identity: ConsoleIdentity,
    ) -> Result<Vec<AdminTeamRow>, ConsoleError> {
        self.client.admin_teams(identity.user_id()).await
    }

    async fn team_detail(
        &self,
        identity: ConsoleIdentity,
        team: TeamId,
    ) -> Result<Option<AdminTeamView>, ConsoleError> {
        self.client.admin_team(identity.user_id(), &team).await
    }

    async fn pool_view(&self, identity: ConsoleIdentity) -> Result<AdminPoolView, ConsoleError> {
        self.client.admin_pool(identity.user_id()).await
    }

    async fn add_pool_key(
        &self,
        identity: ConsoleIdentity,
        secret: String,
    ) -> Result<(), ConsoleError> {
        self.client
            .admin_add_pool_key(identity.user_id(), &secret)
            .await
    }

    async fn set_pool_key_enabled(
        &self,
        identity: ConsoleIdentity,
        key: KeyId,
        enabled: bool,
    ) -> Result<(), ConsoleError> {
        self.client
            .admin_set_pool_key_enabled(identity.user_id(), &key, enabled)
            .await
    }

    fn now_unix(&self) -> u64 {
        now_unix_seconds()
    }
}

#[cfg(test)]
mod tests;
