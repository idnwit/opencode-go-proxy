//! Member and team directory operations on the admin service.
//!
//! These methods close the read side of the directory domain: member
//! listing and detail, member enablement toggles, and team listing, detail,
//! and membership reads. Writes that provision members or teams from other
//! inputs live in `service.rs`.

use ocp_kernel_accounts::{Member, Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};

use crate::error::AdminError;
use crate::service::AdminService;

/// Copies a quota policy dimension by dimension; kernel invariant types do
/// not implement `Clone`.
fn copy_policy(source: &QuotaPolicy) -> QuotaPolicy {
    QuotaPolicy::from_dimensions(
        source
            .iter()
            .map(|(dimension, bound)| (dimension.clone(), *bound))
            .collect(),
    )
}

impl<S> AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    /// Lists all members in deterministic id order.
    pub async fn list_members(&self) -> Result<Vec<Member>, AdminError> {
        let mut members = self.storage().list_members().await?;
        members.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(members)
    }

    /// Reads one member by id; unknown members fail with `admin_not_found`.
    pub async fn read_member(&self, id: &UserId) -> Result<Member, AdminError> {
        self.storage()
            .find_member(id)
            .await?
            .ok_or(AdminError::NotFound("member"))
    }

    /// Sets operator-controlled enablement for one member.
    ///
    /// `docs/specs/core/05-admin-api.md`: disabling a member rejects new
    /// requests immediately, because token-hash lookups drop disabled
    /// members inside the storage adapter; in-flight streams finish.
    pub async fn set_member_enabled(&self, id: &UserId, enabled: bool) -> Result<(), AdminError> {
        let member = self.read_member(id).await?;
        // Reconstructing an already valid member cannot fail validation.
        let updated = Member::new(
            member.id().clone(),
            member.clerk_subject().to_owned(),
            member.email().to_owned(),
            member.display_name().to_owned(),
            member.role(),
            enabled,
            member.private_policy().map(copy_policy),
        )
        .map_err(|_| AdminError::BackendUnavailable)?;
        Ok(self.storage().upsert_member(&updated).await?)
    }

    /// Lists all teams in deterministic id order.
    pub async fn list_teams(&self) -> Result<Vec<Team>, AdminError> {
        let mut teams = self.storage().list_teams().await?;
        teams.sort_by(|a, b| a.id().cmp(b.id()));
        Ok(teams)
    }

    /// Reads one team by id; unknown teams fail with `admin_not_found`.
    pub async fn read_team(&self, id: &TeamId) -> Result<Team, AdminError> {
        self.storage()
            .find_team(id)
            .await?
            .ok_or(AdminError::NotFound("team"))
    }

    /// Lists one team's memberships in deterministic member-id order.
    pub async fn team_memberships(&self, team: &TeamId) -> Result<Vec<TeamMembership>, AdminError> {
        Ok(self.storage().memberships_for_team(team).await?)
    }

    /// Replaces a team's name and per-member allocation policy.
    ///
    /// The creation time of an existing team is preserved; replacing a team
    /// that does not exist creates it with the current injected time,
    /// matching the create-or-replace semantics of the storage port.
    pub async fn replace_team(
        &self,
        id: &TeamId,
        name: String,
        policy: QuotaPolicy,
    ) -> Result<(), AdminError> {
        let created_at = match self.storage().find_team(id).await? {
            Some(existing) => existing.created_at_unix(),
            None => self.now_unix(),
        };
        let team = Team::new(id.clone(), name, policy, created_at)
            .map_err(|_| AdminError::InvalidInput("team name must be 1–64 characters"))?;
        Ok(self.storage().upsert_team(&team).await?)
    }

    /// Lists one member's team memberships in deterministic team-id order.
    pub async fn member_memberships(
        &self,
        user: &UserId,
    ) -> Result<Vec<TeamMembership>, AdminError> {
        Ok(self.storage().memberships_for_member(user).await?)
    }
}
