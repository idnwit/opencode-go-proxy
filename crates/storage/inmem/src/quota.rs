//! `QuotaStore` implementation: private policies, teams, memberships.

use ocp_kernel_accounts::{Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{QuotaStore, StorageError};

use crate::{InMemoryStorage, rebuild};

impl QuotaStore for InMemoryStorage {
    async fn private_policy(&self, user: &UserId) -> Result<Option<QuotaPolicy>, StorageError> {
        self.read(|state| Ok(state.private_policies.get(user).map(rebuild::policy)))
    }

    async fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), StorageError> {
        self.write(|state| {
            match policy {
                Some(policy) => {
                    state
                        .private_policies
                        .insert(user.clone(), rebuild::policy(&policy));
                }
                None => {
                    state.private_policies.remove(user);
                }
            }
            Ok(())
        })
    }

    async fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<QuotaPolicy>, StorageError> {
        self.read(|state| {
            Ok(state
                .teams
                .values()
                .filter(|team| {
                    state
                        .memberships
                        .contains_key(&(team.id().clone(), user.clone()))
                })
                .map(|team| rebuild::policy(team.policy()))
                .collect())
        })
    }

    async fn upsert_team(&self, team: &Team) -> Result<(), StorageError> {
        let copy = rebuild::team(team)?;
        self.write(|state| {
            // Team names are unique across the store; the check and write share
            // one critical section so concurrent upserts cannot both succeed.
            let duplicate_name = state
                .teams
                .values()
                .any(|existing| existing.id() != copy.id() && existing.name() == copy.name());
            if duplicate_name {
                return Err(StorageError::Conflict);
            }
            state.teams.insert(copy.id().clone(), copy);
            Ok(())
        })
    }

    async fn find_team(&self, id: &TeamId) -> Result<Option<Team>, StorageError> {
        self.read(|state| state.teams.get(id).map(rebuild::team).transpose())
    }

    async fn list_teams(&self) -> Result<Vec<Team>, StorageError> {
        self.read(|state| state.teams.values().map(rebuild::team).collect())
    }

    async fn delete_team(&self, id: &TeamId) -> Result<(), StorageError> {
        self.write(|state| {
            if state.teams.remove(id).is_none() {
                return Err(StorageError::NotFound);
            }
            state.memberships.retain(|(team, _), _| team != id);
            Ok(())
        })
    }

    async fn upsert_membership(&self, membership: &TeamMembership) -> Result<(), StorageError> {
        self.write(|state| {
            state.memberships.insert(
                (membership.team_id().clone(), membership.user_id().clone()),
                membership.created_at_unix(),
            );
        });
        Ok(())
    }

    async fn memberships_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        self.read(|state| {
            Ok(state
                .memberships
                .iter()
                .filter(|((_, member), _)| member == user)
                .map(|((team, member), created)| {
                    TeamMembership::new(team.clone(), member.clone(), *created)
                })
                .collect())
        })
    }

    async fn memberships_for_team(
        &self,
        team: &TeamId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        self.read(|state| {
            Ok(state
                .memberships
                .iter()
                .filter(|((owner, _), _)| owner == team)
                .map(|((owner, member), created)| {
                    TeamMembership::new(owner.clone(), member.clone(), *created)
                })
                .collect())
        })
    }

    async fn remove_membership(&self, team: &TeamId, user: &UserId) -> Result<(), StorageError> {
        self.write(|state| {
            let removed = state.memberships.remove(&(team.clone(), user.clone()));
            if removed.is_some() {
                Ok(())
            } else {
                Err(StorageError::NotFound)
            }
        })
    }
}
