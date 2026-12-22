use ocp_kernel_accounts::{Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{QuotaStore, StorageError};

use crate::{
    SqlStorage, codec,
    error::map_error,
    models::{MembershipRow, PrivatePolicyRow, TeamRow},
    storage::begin_tx,
};

pub(crate) async fn upsert_policy_row(
    executor: &mut dyn toasty::Executor,
    user_id: &str,
    encoded: String,
) -> Result<(), StorageError> {
    let existing = PrivatePolicyRow::filter_by_user_id(user_id)
        .first()
        .exec(executor)
        .await
        .map_err(map_error)?;
    match existing {
        Some(mut row) => {
            row.update()
                .policy(encoded)
                .exec(executor)
                .await
                .map_err(map_error)?;
        }
        None => {
            PrivatePolicyRow::create()
                .user_id(user_id)
                .policy(encoded)
                .exec(executor)
                .await
                .map_err(map_error)?;
        }
    }
    Ok(())
}

fn team_from_row(row: TeamRow) -> Result<Team, StorageError> {
    let policy = codec::decode_policy(&row.policy)?;
    Team::new(TeamId::new(row.id), row.name, policy, row.created_at_unix)
        .map_err(|_| StorageError::Unavailable)
}

fn membership_from_row(row: MembershipRow) -> TeamMembership {
    TeamMembership::new(
        TeamId::new(row.team_id),
        UserId::new(row.user_id),
        row.created_at_unix,
    )
}

/// Reads one member's memberships.
///
/// SQL narrows the rows; the exact comparison stays because MySQL's default
/// collation compares ids case-insensitively, and one member must never
/// inherit another's teams.
async fn memberships_of(
    executor: &mut dyn toasty::Executor,
    user: &UserId,
) -> Result<Vec<MembershipRow>, StorageError> {
    let mut rows = MembershipRow::all()
        .filter(MembershipRow::fields().user_id().eq(user.as_str()))
        .exec(executor)
        .await
        .map_err(map_error)?;
    rows.retain(|row| row.user_id == user.as_str());
    Ok(rows)
}

impl QuotaStore for SqlStorage {
    async fn private_policy(&self, user: &UserId) -> Result<Option<QuotaPolicy>, StorageError> {
        let mut db = self.db();
        let row = PrivatePolicyRow::filter_by_user_id(user.as_str())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        row.map(|row| codec::decode_policy(&row.policy)).transpose()
    }

    async fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let Some(policy) = policy else {
            PrivatePolicyRow::filter_by_user_id(user.as_str())
                .delete()
                .exec(&mut db)
                .await
                .map_err(map_error)?;
            return Ok(());
        };
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        upsert_policy_row(&mut tx, user.as_str(), codec::encode_policy(&policy)).await?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<QuotaPolicy>, StorageError> {
        let mut db = self.db();
        let team_ids: Vec<String> = memberships_of(&mut db, user)
            .await?
            .into_iter()
            .map(|row| row.team_id)
            .collect();
        if team_ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut teams = TeamRow::all()
            .filter(TeamRow::fields().id().in_list(team_ids.clone()))
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        teams.retain(|team| team_ids.contains(&team.id));
        teams.sort_by(|left, right| left.id.cmp(&right.id));
        teams
            .into_iter()
            .map(|team| codec::decode_policy(&team.policy))
            .collect()
    }

    async fn upsert_team(&self, team: &Team) -> Result<(), StorageError> {
        let encoded = codec::encode_policy(team.policy());
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let duplicate = TeamRow::filter_by_name(team.name())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        if let Some(existing) = duplicate
            && existing.id != team.id().as_str()
        {
            return Err(StorageError::Conflict);
        }
        let existing = TeamRow::filter_by_id(team.id().as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        match existing {
            Some(mut row) => {
                row.update()
                    .name(team.name())
                    .policy(encoded)
                    .created_at_unix(team.created_at_unix())
                    .exec(&mut tx)
                    .await
                    .map_err(map_error)?;
            }
            None => {
                TeamRow::create()
                    .id(team.id().as_str())
                    .name(team.name())
                    .policy(encoded)
                    .created_at_unix(team.created_at_unix())
                    .exec(&mut tx)
                    .await
                    .map_err(map_error)?;
            }
        }
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn find_team(&self, id: &TeamId) -> Result<Option<Team>, StorageError> {
        let mut db = self.db();
        let row = TeamRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        row.map(team_from_row).transpose()
    }

    async fn list_teams(&self) -> Result<Vec<Team>, StorageError> {
        let mut db = self.db();
        let mut rows = TeamRow::all().exec(&mut db).await.map_err(map_error)?;
        rows.sort_by(|left, right| left.id.cmp(&right.id));
        rows.into_iter().map(team_from_row).collect()
    }

    async fn delete_team(&self, id: &TeamId) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = TeamRow::filter_by_id(id.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        if existing.is_none() {
            return Err(StorageError::NotFound);
        }
        MembershipRow::filter_by_team_id(id.as_str())
            .delete()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        TeamRow::filter_by_id(id.as_str())
            .delete()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn upsert_membership(&self, membership: &TeamMembership) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = MembershipRow::filter_by_team_id_and_user_id(
            membership.team_id().as_str(),
            membership.user_id().as_str(),
        )
        .first()
        .exec(&mut tx)
        .await
        .map_err(map_error)?;
        match existing {
            Some(mut row) => {
                row.update()
                    .created_at_unix(membership.created_at_unix())
                    .exec(&mut tx)
                    .await
                    .map_err(map_error)?;
            }
            None => {
                MembershipRow::create()
                    .team_id(membership.team_id().as_str())
                    .user_id(membership.user_id().as_str())
                    .created_at_unix(membership.created_at_unix())
                    .exec(&mut tx)
                    .await
                    .map_err(map_error)?;
            }
        }
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn remove_membership(&self, team: &TeamId, user: &UserId) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let existing = MembershipRow::filter_by_team_id_and_user_id(team.as_str(), user.as_str())
            .first()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        if existing.is_none() {
            return Err(StorageError::NotFound);
        }
        MembershipRow::filter_by_team_id_and_user_id(team.as_str(), user.as_str())
            .delete()
            .exec(&mut tx)
            .await
            .map_err(map_error)?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn memberships_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        let mut db = self.db();
        let mut rows = memberships_of(&mut db, user).await?;
        rows.sort_by(|left, right| {
            left.team_id
                .cmp(&right.team_id)
                .then_with(|| left.user_id.cmp(&right.user_id))
        });
        Ok(rows.into_iter().map(membership_from_row).collect())
    }

    async fn memberships_for_team(
        &self,
        team: &TeamId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        let mut db = self.db();
        let mut rows = MembershipRow::filter_by_team_id(team.as_str())
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        rows.retain(|row| row.team_id == team.as_str());
        rows.sort_by(|left, right| {
            left.user_id
                .cmp(&right.user_id)
                .then_with(|| left.team_id.cmp(&right.team_id))
        });
        Ok(rows.into_iter().map(membership_from_row).collect())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use ocp_kernel_accounts::Team;
    use ocp_storage_contract::{QuotaStore, StorageError};

    #[tokio::test]
    async fn corrupt_team_row_fails_closed_as_unavailable() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        let team = Team::new(
            TeamId::new("red"),
            "Red Team".to_owned(),
            QuotaPolicy::empty(),
            1_000,
        )
        .expect("valid team");
        storage.upsert_team(&team).await.expect("seed team");
        let mut db = storage.db();
        toasty::sql::query("UPDATE teams SET name = '' WHERE id = 'red'")
            .exec(&mut db)
            .await
            .expect("corrupt team");
        let found = storage.find_team(&TeamId::new("red")).await;
        assert!(
            matches!(found, Err(StorageError::Unavailable)),
            "case=corrupt_team_find"
        );
        let listed = storage.list_teams().await;
        assert!(
            matches!(listed, Err(StorageError::Unavailable)),
            "case=corrupt_team_list"
        );
    }

    #[tokio::test]
    async fn membership_reads_never_load_unrelated_rows() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        for (team, user) in [("red", "alice"), ("blue", "bob")] {
            let row = Team::new(
                TeamId::new(team),
                format!("Team {team}"),
                QuotaPolicy::empty(),
                1_000,
            )
            .expect("valid team");
            storage.upsert_team(&row).await.expect("seed team");
            storage
                .upsert_membership(&TeamMembership::new(
                    TeamId::new(team),
                    UserId::new(user),
                    1_000,
                ))
                .await
                .expect("seed membership");
        }
        // Unreadable rows prove whether the adapter materializes them.
        let mut db = storage.db();
        for sql in [
            "UPDATE teams SET created_at_unix = 'unreadable' WHERE id = 'blue'",
            "UPDATE memberships SET created_at_unix = 'unreadable' WHERE team_id = 'blue'",
        ] {
            toasty::sql::query(sql)
                .exec(&mut db)
                .await
                .expect("corrupt unrelated row");
        }
        let alice = UserId::new("alice");
        let policies = storage.team_policies_for_member(&alice).await;
        assert_eq!(policies.expect("policies").len(), 1, "case=policies");
        let by_member = storage.memberships_for_member(&alice).await;
        assert_eq!(by_member.expect("memberships").len(), 1, "case=by-member");
        let by_team = storage.memberships_for_team(&TeamId::new("red")).await;
        assert_eq!(by_team.expect("memberships").len(), 1, "case=by-team");
    }
}
