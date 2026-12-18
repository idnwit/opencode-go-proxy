//! QuotaStore contract tests: private policies, teams, memberships.
#![cfg(feature = "sqlite")]

mod util;

use std::collections::BTreeMap;

use ocp_kernel_accounts::{Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy};
use ocp_storage_contract::{QuotaStore, StorageError};

fn policy(amount: u64) -> QuotaPolicy {
    let mut dimensions = BTreeMap::new();
    dimensions.insert(Dimension::TokensTotal, QuotaBound::Finite(amount));
    QuotaPolicy::from_dimensions(dimensions)
}

fn team(id: &str, amount: u64) -> Team {
    Team::new(TeamId::new(id), format!("team-{id}"), policy(amount), 1_000).expect("valid team")
}

fn membership(team: &str, user: &str) -> TeamMembership {
    TeamMembership::new(TeamId::new(team), UserId::new(user), 1_000)
}

#[tokio::test]
async fn private_policy_is_absent_before_set() {
    let storage = util::storage().await;
    let got = storage
        .private_policy(&UserId::new("alice"))
        .await
        .expect("read");
    assert!(got.is_none());
}

#[tokio::test]
async fn set_private_policy_roundtrips_and_replaces() {
    let storage = util::storage().await;
    let user = UserId::new("alice");
    storage
        .set_private_policy(&user, Some(policy(100)))
        .await
        .expect("set");
    let got = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("present");
    assert_eq!(
        got.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(100))
    );

    storage
        .set_private_policy(&user, Some(policy(200)))
        .await
        .expect("replace");
    let got = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("present");
    assert_eq!(
        got.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(200))
    );
}

#[tokio::test]
async fn set_private_policy_none_removes() {
    let storage = util::storage().await;
    let user = UserId::new("alice");
    storage
        .set_private_policy(&user, Some(policy(100)))
        .await
        .expect("set");
    storage
        .set_private_policy(&user, None)
        .await
        .expect("clear");
    assert!(storage.private_policy(&user).await.expect("read").is_none());
}

#[tokio::test]
async fn team_policies_follow_memberships() {
    let storage = util::storage().await;
    let alice = UserId::new("alice");
    let bob = UserId::new("bob");
    storage.upsert_team(&team("red", 10)).await.expect("team");
    storage.upsert_team(&team("blue", 20)).await.expect("team");
    storage
        .upsert_membership(&membership("red", "alice"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("blue", "alice"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("red", "bob"))
        .await
        .expect("membership");

    let alice_policies = storage
        .team_policies_for_member(&alice)
        .await
        .expect("policies");
    assert_eq!(alice_policies.len(), 2, "both team allocations apply");
    let totals: Vec<u64> = alice_policies
        .iter()
        .filter_map(|p| match p.get(&Dimension::TokensTotal) {
            Some(QuotaBound::Finite(v)) => Some(v),
            _ => None,
        })
        .collect();
    assert_eq!(
        totals,
        vec![20, 10],
        "deterministic team-id order: blue before red"
    );

    let bob_policies = storage
        .team_policies_for_member(&bob)
        .await
        .expect("policies");
    assert_eq!(bob_policies.len(), 1);
}

#[tokio::test]
async fn remove_membership_drops_team_policy() {
    let storage = util::storage().await;
    let alice = UserId::new("alice");
    storage.upsert_team(&team("red", 10)).await.expect("team");
    storage
        .upsert_membership(&membership("red", "alice"))
        .await
        .expect("membership");
    storage
        .remove_membership(&TeamId::new("red"), &alice)
        .await
        .expect("remove");
    let policies = storage
        .team_policies_for_member(&alice)
        .await
        .expect("policies");
    assert!(policies.is_empty());
}

#[tokio::test]
async fn remove_unknown_membership_is_not_found() {
    let storage = util::storage().await;
    let error = storage
        .remove_membership(&TeamId::new("ghost"), &UserId::new("alice"))
        .await
        .expect_err("missing membership");
    assert_eq!(error, StorageError::NotFound);
}

#[tokio::test]
async fn upsert_team_replaces_policy() {
    let storage = util::storage().await;
    let alice = UserId::new("alice");
    storage.upsert_team(&team("red", 10)).await.expect("team");
    storage
        .upsert_membership(&membership("red", "alice"))
        .await
        .expect("membership");
    storage
        .upsert_team(&team("red", 99))
        .await
        .expect("replace team");
    let policies = storage
        .team_policies_for_member(&alice)
        .await
        .expect("policies");
    assert_eq!(
        policies[0].get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(99)),
        "replaced policy is visible"
    );
}

#[tokio::test]
async fn find_team_returns_none_for_unknown_id() {
    let storage = util::storage().await;
    let found = storage
        .find_team(&TeamId::new("ghost"))
        .await
        .expect("read succeeds");
    assert!(found.is_none());
}

#[tokio::test]
async fn find_team_roundtrips_name_policy_and_created_at() {
    let storage = util::storage().await;
    storage.upsert_team(&team("red", 10)).await.expect("team");
    let found = storage
        .find_team(&TeamId::new("red"))
        .await
        .expect("read succeeds")
        .expect("team exists");
    assert_eq!(found.name(), "team-red");
    assert_eq!(found.created_at_unix(), 1_000);
    assert_eq!(
        found.policy().get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(10))
    );
}

#[tokio::test]
async fn list_teams_returns_all_in_deterministic_id_order() {
    let storage = util::storage().await;
    for id in ["red", "amber", "blue"] {
        storage.upsert_team(&team(id, 10)).await.expect("team");
    }
    let teams = storage.list_teams().await.expect("list succeeds");
    let ids: Vec<&str> = teams.iter().map(|t| t.id().as_str()).collect();
    assert_eq!(ids, vec!["amber", "blue", "red"], "sorted by team id");
}

#[tokio::test]
async fn memberships_for_member_lists_teams_in_team_id_order() {
    let storage = util::storage().await;
    storage
        .upsert_membership(&membership("red", "alice"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("blue", "alice"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("red", "bob"))
        .await
        .expect("membership");

    let alice = storage
        .memberships_for_member(&UserId::new("alice"))
        .await
        .expect("list");
    let teams: Vec<&str> = alice.iter().map(|m| m.team_id().as_str()).collect();
    assert_eq!(teams, vec!["blue", "red"], "sorted by team id");
    assert!(
        alice.iter().all(|m| m.user_id().as_str() == "alice"),
        "only alice's memberships"
    );
    assert!(
        alice.iter().all(|m| m.created_at_unix() == 1_000),
        "creation time round-trips"
    );

    let nobody = storage
        .memberships_for_member(&UserId::new("ghost"))
        .await
        .expect("list");
    assert!(nobody.is_empty());
}

#[tokio::test]
async fn memberships_for_team_lists_users_in_user_id_order() {
    let storage = util::storage().await;
    storage
        .upsert_membership(&membership("red", "carol"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("red", "alice"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("blue", "bob"))
        .await
        .expect("membership");

    let red = storage
        .memberships_for_team(&TeamId::new("red"))
        .await
        .expect("list");
    let users: Vec<&str> = red.iter().map(|m| m.user_id().as_str()).collect();
    assert_eq!(users, vec!["alice", "carol"], "sorted by member id");
    assert!(
        red.iter().all(|m| m.team_id().as_str() == "red"),
        "only red's memberships"
    );

    let empty = storage
        .memberships_for_team(&TeamId::new("ghost"))
        .await
        .expect("list");
    assert!(empty.is_empty());
}

#[tokio::test]
async fn removed_membership_disappears_from_listings() {
    let storage = util::storage().await;
    storage
        .upsert_membership(&membership("red", "alice"))
        .await
        .expect("membership");
    storage
        .remove_membership(&TeamId::new("red"), &UserId::new("alice"))
        .await
        .expect("remove");
    assert!(
        storage
            .memberships_for_member(&UserId::new("alice"))
            .await
            .expect("list")
            .is_empty()
    );
    assert!(
        storage
            .memberships_for_team(&TeamId::new("red"))
            .await
            .expect("list")
            .is_empty()
    );
}

fn full_entries() -> Vec<(Dimension, QuotaBound)> {
    vec![
        (Dimension::TokensTotal, QuotaBound::Unlimited),
        (
            Dimension::TokensModel(ModelId::new("provider/model:β-1.2").expect("valid model id")),
            QuotaBound::Finite(0),
        ),
        (Dimension::CostTotal, QuotaBound::Finite(u64::MAX)),
        (
            Dimension::CostModel(ModelId::new("openai/gpt-5.2").expect("valid model id")),
            QuotaBound::Unlimited,
        ),
    ]
}

fn full_policy() -> QuotaPolicy {
    QuotaPolicy::from_dimensions(
        full_entries()
            .into_iter()
            .collect::<BTreeMap<Dimension, QuotaBound>>(),
    )
}

fn entries(policy: &QuotaPolicy) -> Vec<(Dimension, QuotaBound)> {
    policy
        .iter()
        .map(|(dimension, bound)| (dimension.clone(), *bound))
        .collect()
}

#[tokio::test]
async fn private_policy_roundtrips_every_dimension_and_bound() {
    let storage = util::storage().await;
    let user = UserId::new("alice");
    storage
        .set_private_policy(&user, Some(full_policy()))
        .await
        .expect("set");
    let got = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("policy present");
    assert_eq!(
        entries(&got),
        full_entries(),
        "case=all_dimensions_and_bounds"
    );

    storage
        .set_private_policy(&user, Some(QuotaPolicy::empty()))
        .await
        .expect("set empty");
    let got = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("empty policy present");
    assert!(entries(&got).is_empty(), "case=empty_policy_present");
}

#[tokio::test]
async fn team_policy_roundtrips_every_dimension_and_bound() {
    let storage = util::storage().await;
    let team = Team::new(
        TeamId::new("ops"),
        "Operations".to_owned(),
        full_policy(),
        5_000,
    )
    .expect("valid team");
    storage.upsert_team(&team).await.expect("upsert");
    let found = storage
        .find_team(&TeamId::new("ops"))
        .await
        .expect("read")
        .expect("team present");
    assert_eq!(found.name(), "Operations");
    assert_eq!(found.created_at_unix(), 5_000);
    assert_eq!(
        entries(found.policy()),
        full_entries(),
        "case=team_all_dimensions_and_bounds"
    );
}

fn named_team(id: &str, name: &str, amount: u64) -> Team {
    Team::new(TeamId::new(id), name.to_owned(), policy(amount), 1_000).expect("valid team")
}

#[tokio::test]
async fn duplicate_team_name_conflicts_without_mutation() {
    let storage = util::storage().await;
    storage
        .upsert_team(&named_team("red", "Shared", 10))
        .await
        .expect("first team");
    storage
        .upsert_team(&named_team("blue", "Blue", 20))
        .await
        .expect("second team");

    let conflict = storage
        .upsert_team(&named_team("green", "Shared", 30))
        .await
        .expect_err("duplicate name conflicts");
    assert_eq!(conflict, StorageError::Conflict, "case=duplicate-name");

    // Re-upserting the same team id while keeping its own name succeeds.
    storage
        .upsert_team(&named_team("red", "Shared", 99))
        .await
        .expect("same-name update");
    let red = storage
        .find_team(&TeamId::new("red"))
        .await
        .expect("read")
        .expect("red exists");
    assert_eq!(
        red.policy().get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(99)),
        "case=same-id-update-applied"
    );

    // Renaming onto another team's name conflicts and leaves the team intact.
    let rename = storage
        .upsert_team(&named_team("blue", "Shared", 50))
        .await
        .expect_err("rename onto existing name conflicts");
    assert_eq!(rename, StorageError::Conflict, "case=rename-conflict");
    let blue = storage
        .find_team(&TeamId::new("blue"))
        .await
        .expect("read")
        .expect("blue exists");
    assert_eq!(blue.name(), "Blue", "case=rejected-rename-preserved");
    assert_eq!(
        blue.policy().get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(20)),
        "case=rejected-rename-policy-preserved"
    );
    assert!(
        storage
            .find_team(&TeamId::new("green"))
            .await
            .expect("read")
            .is_none(),
        "case=rejected-create-stored-nothing"
    );
}

#[tokio::test]
async fn delete_team_cascades_memberships_and_rejects_missing() {
    let storage = util::storage().await;
    storage.upsert_team(&team("red", 10)).await.expect("team");
    storage.upsert_team(&team("blue", 20)).await.expect("team");
    storage
        .upsert_membership(&membership("red", "alice"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("red", "bob"))
        .await
        .expect("membership");
    storage
        .upsert_membership(&membership("blue", "alice"))
        .await
        .expect("membership");

    storage
        .delete_team(&TeamId::new("red"))
        .await
        .expect("delete red");
    assert!(
        storage
            .find_team(&TeamId::new("red"))
            .await
            .expect("find")
            .is_none(),
        "case=team removed"
    );
    assert!(
        storage
            .memberships_for_team(&TeamId::new("red"))
            .await
            .expect("red memberships")
            .is_empty(),
        "case=red memberships cascaded"
    );
    let alice = storage
        .memberships_for_member(&UserId::new("alice"))
        .await
        .expect("alice memberships");
    assert_eq!(alice.len(), 1, "case=other team's membership preserved");
    assert_eq!(alice[0].team_id().as_str(), "blue", "case=blue remains");

    let missing = storage.delete_team(&TeamId::new("red")).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound)),
        "case=missing team not found"
    );
}
