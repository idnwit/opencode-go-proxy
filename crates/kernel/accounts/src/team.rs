use ocp_kernel_quota::QuotaPolicy;

use crate::{AccountError, TeamId, UserId};

/// A team whose policy is allocated face-value to every member.
pub struct Team {
    id: TeamId,
    name: String,
    policy: QuotaPolicy,
    created_at_unix: u64,
}

impl Team {
    /// Creates a validated team aggregate.
    ///
    /// Team names are 1–64 characters. Name uniqueness is enforced by the
    /// storage port, not the kernel.
    pub fn new(
        id: TeamId,
        name: String,
        policy: QuotaPolicy,
        created_at_unix: u64,
    ) -> Result<Self, AccountError> {
        let len = name.chars().count();
        if !(1..=64).contains(&len) {
            return Err(AccountError::InvalidName);
        }
        Ok(Self {
            id,
            name,
            policy,
            created_at_unix,
        })
    }

    /// Returns the team id.
    pub fn id(&self) -> &TeamId {
        &self.id
    }
    /// Returns the unique team name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Returns the per-member allocation policy.
    pub fn policy(&self) -> &QuotaPolicy {
        &self.policy
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
}

/// Bare membership in one team.
///
/// Membership carries no quota fields: the team's face-value policy applies
/// to every member uniformly and nothing is shared between members.
pub struct TeamMembership {
    team_id: TeamId,
    user_id: UserId,
    created_at_unix: u64,
}

impl TeamMembership {
    /// Creates a bare membership.
    pub fn new(team_id: TeamId, user_id: UserId, created_at_unix: u64) -> Self {
        Self {
            team_id,
            user_id,
            created_at_unix,
        }
    }

    /// Returns the team id.
    pub fn team_id(&self) -> &TeamId {
        &self.team_id
    }
    /// Returns the member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
}
