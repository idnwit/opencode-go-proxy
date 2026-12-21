//! `Team` use cases of the console application service.

use super::*;

impl<S, U> ConsoleUseCases<S, U>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
{
    /// Creates a team with a generated id; admin only.
    pub async fn create_team(
        &self,
        identity: &ConsoleIdentity,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<ocp_kernel_accounts::TeamId, ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::create_team(
            self.storage(),
            name,
            policy,
            &self.randomness,
            self.now_unix(),
        )
        .await
    }

    /// Updates a team name and uniform per-member policy; admin only.
    pub async fn update_team(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::update_team(self.storage(), team, name, policy).await
    }

    /// Deletes a team and cascades memberships; admin only.
    pub async fn delete_team(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::delete_team(self.storage(), team).await
    }

    /// Adds one member to a team; admin only.
    pub async fn add_team_member(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        user: &UserId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::add_team_member(self.storage(), team, user, self.now_unix()).await
    }

    /// Removes one member from a team; admin only.
    pub async fn remove_team_member(
        &self,
        identity: &ConsoleIdentity,
        team: &ocp_kernel_accounts::TeamId,
        user: &UserId,
    ) -> Result<(), ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::remove_team_member(self.storage(), team, user).await
    }

    /// Lists teams for the admin teams page.
    pub async fn admin_teams_list(
        &self,
        identity: &ConsoleIdentity,
    ) -> Result<Vec<crate::admin_teams::AdminTeamRow>, ConsoleError> {
        require_admin(identity)?;
        crate::admin_teams::teams_list(self.storage(), self.now_unix()).await
    }
}
