//! Quota policy, team, and membership persistence port.

use std::future::Future;

use ocp_kernel_accounts::{Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::QuotaPolicy;

use crate::error::StorageError;

/// Quota-policy and team persistence port.
pub trait QuotaStore {
    /// Reads one member's private policy. This port is the single source of
    /// truth for private policies; copies carried on member aggregates are
    /// write-time sync input only.
    fn private_policy(
        &self,
        user: &UserId,
    ) -> impl Future<Output = Result<Option<QuotaPolicy>, StorageError>> + Send;
    /// Replaces one member's private policy.
    fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Reads the policies of every team one member belongs to.
    fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> impl Future<Output = Result<Vec<QuotaPolicy>, StorageError>> + Send;
    /// Creates or replaces a team and its allocation policy.
    ///
    /// Team names are unique: an upsert whose name is held by another team
    /// fails with [`StorageError::Conflict`], atomically with no mutation.
    /// Re-upserting a team while keeping its own name succeeds.
    fn upsert_team(&self, team: &Team) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Reads one team by id.
    fn find_team(
        &self,
        id: &TeamId,
    ) -> impl Future<Output = Result<Option<Team>, StorageError>> + Send;
    /// Lists all teams in deterministic id order.
    fn list_teams(&self) -> impl Future<Output = Result<Vec<Team>, StorageError>> + Send;
    /// Deletes one team and cascades every membership in it.
    ///
    /// Deleting an absent team returns [`StorageError::NotFound`]. The team
    /// row and its memberships are removed atomically.
    fn delete_team(&self, id: &TeamId) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Creates or replaces bare team membership.
    fn upsert_membership(
        &self,
        membership: &TeamMembership,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Removes one bare membership.
    fn remove_membership(
        &self,
        team: &TeamId,
        user: &UserId,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Lists one member's team memberships in deterministic team-id order.
    fn memberships_for_member(
        &self,
        user: &UserId,
    ) -> impl Future<Output = Result<Vec<TeamMembership>, StorageError>> + Send;
    /// Lists one team's memberships in deterministic member-id order.
    fn memberships_for_team(
        &self,
        team: &TeamId,
    ) -> impl Future<Output = Result<Vec<TeamMembership>, StorageError>> + Send;
}
