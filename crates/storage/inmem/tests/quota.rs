//! QuotaStore contract tests: private policies, teams, memberships.

mod util;

use std::collections::BTreeMap;

use ocp_kernel_accounts::{Team, TeamId, TeamMembership, UserId};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_storage_contract::{QuotaStore, StorageError};
use ocp_storage_inmem::InMemoryStorage;
use util::block_on;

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

#[test]
fn private_policy_is_absent_before_set() {
    let storage = InMemoryStorage::new();
    let got = block_on(storage.private_policy(&UserId::new("alice"))).expect("read");
    assert!(got.is_none());
}

#[test]
fn set_private_policy_roundtrips_and_replaces() {
    let storage = InMemoryStorage::new();
    let user = UserId::new("alice");
    block_on(storage.set_private_policy(&user, Some(policy(100)))).expect("set");
    let got = block_on(storage.private_policy(&user))
        .expect("read")
        .expect("present");
    assert_eq!(
        got.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(100))
    );

    block_on(storage.set_private_policy(&user, Some(policy(200)))).expect("replace");
    let got = block_on(storage.private_policy(&user))
        .expect("read")
        .expect("present");
    assert_eq!(
        got.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(200))
    );
}

#[test]
fn set_private_policy_none_removes() {
    let storage = InMemoryStorage::new();
    let user = UserId::new("alice");
    block_on(storage.set_private_policy(&user, Some(policy(100)))).expect("set");
    block_on(storage.set_private_policy(&user, None)).expect("clear");
    assert!(
        block_on(storage.private_policy(&user))
            .expect("read")
            .is_none()
    );
}

#[test]
fn team_policies_follow_memberships() {
    let storage = InMemoryStorage::new();
    let alice = UserId::new("alice");
    let bob = UserId::new("bob");
    block_on(storage.upsert_team(&team("red", 10))).expect("team");
    block_on(storage.upsert_team(&team("blue", 20))).expect("team");
    block_on(storage.upsert_membership(&membership("red", "alice"))).expect("membership");
    block_on(storage.upsert_membership(&membership("blue", "alice"))).expect("membership");
    block_on(storage.upsert_membership(&membership("red", "bob"))).expect("membership");

    let alice_policies = block_on(storage.team_policies_for_member(&alice)).expect("policies");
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

    let bob_policies = block_on(storage.team_policies_for_member(&bob)).expect("policies");
    assert_eq!(bob_policies.len(), 1);
}

#[test]
fn remove_membership_drops_team_policy() {
    let storage = InMemoryStorage::new();
    let alice = UserId::new("alice");
    block_on(storage.upsert_team(&team("red", 10))).expect("team");
    block_on(storage.upsert_membership(&membership("red", "alice"))).expect("membership");
    block_on(storage.remove_membership(&TeamId::new("red"), &alice)).expect("remove");
    let policies = block_on(storage.team_policies_for_member(&alice)).expect("policies");
    assert!(policies.is_empty());
}

#[test]
fn remove_unknown_membership_is_not_found() {
    let storage = InMemoryStorage::new();
    let error = block_on(storage.remove_membership(&TeamId::new("ghost"), &UserId::new("alice")))
        .expect_err("missing membership");
    assert_eq!(error, StorageError::NotFound);
}

#[test]
fn upsert_team_replaces_policy() {
    let storage = InMemoryStorage::new();
    let alice = UserId::new("alice");
    block_on(storage.upsert_team(&team("red", 10))).expect("team");
    block_on(storage.upsert_membership(&membership("red", "alice"))).expect("membership");
    block_on(storage.upsert_team(&team("red", 99))).expect("replace team");
    let policies = block_on(storage.team_policies_for_member(&alice)).expect("policies");
    assert_eq!(
        policies[0].get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(99)),
        "replaced policy is visible"
    );
}

#[test]
fn find_team_returns_none_for_unknown_id() {
    let storage = InMemoryStorage::new();
    let found = block_on(storage.find_team(&TeamId::new("ghost"))).expect("read succeeds");
    assert!(found.is_none());
}

#[test]
fn find_team_roundtrips_name_policy_and_created_at() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_team(&team("red", 10))).expect("team");
    let found = block_on(storage.find_team(&TeamId::new("red")))
        .expect("read succeeds")
        .expect("team exists");
    assert_eq!(found.name(), "team-red");
    assert_eq!(found.created_at_unix(), 1_000);
    assert_eq!(
        found.policy().get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(10))
    );
}

#[test]
fn list_teams_returns_all_in_deterministic_id_order() {
    let storage = InMemoryStorage::new();
    for id in ["red", "amber", "blue"] {
        block_on(storage.upsert_team(&team(id, 10))).expect("team");
    }
    let teams = block_on(storage.list_teams()).expect("list succeeds");
    let ids: Vec<&str> = teams.iter().map(|t| t.id().as_str()).collect();
    assert_eq!(ids, vec!["amber", "blue", "red"], "sorted by team id");
}

#[test]
fn memberships_for_member_lists_teams_in_team_id_order() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_membership(&membership("red", "alice"))).expect("membership");
    block_on(storage.upsert_membership(&membership("blue", "alice"))).expect("membership");
    block_on(storage.upsert_membership(&membership("red", "bob"))).expect("membership");

    let alice = block_on(storage.memberships_for_member(&UserId::new("alice"))).expect("list");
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

    let nobody = block_on(storage.memberships_for_member(&UserId::new("ghost"))).expect("list");
    assert!(nobody.is_empty());
}

#[test]
fn memberships_for_team_lists_users_in_user_id_order() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_membership(&membership("red", "carol"))).expect("membership");
    block_on(storage.upsert_membership(&membership("red", "alice"))).expect("membership");
    block_on(storage.upsert_membership(&membership("blue", "bob"))).expect("membership");

    let red = block_on(storage.memberships_for_team(&TeamId::new("red"))).expect("list");
    let users: Vec<&str> = red.iter().map(|m| m.user_id().as_str()).collect();
    assert_eq!(users, vec!["alice", "carol"], "sorted by member id");
    assert!(
        red.iter().all(|m| m.team_id().as_str() == "red"),
        "only red's memberships"
    );

    let empty = block_on(storage.memberships_for_team(&TeamId::new("ghost"))).expect("list");
    assert!(empty.is_empty());
}

#[test]
fn removed_membership_disappears_from_listings() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_membership(&membership("red", "alice"))).expect("membership");
    block_on(storage.remove_membership(&TeamId::new("red"), &UserId::new("alice")))
        .expect("remove");
    assert!(
        block_on(storage.memberships_for_member(&UserId::new("alice")))
            .expect("list")
            .is_empty()
    );
    assert!(
        block_on(storage.memberships_for_team(&TeamId::new("red")))
            .expect("list")
            .is_empty()
    );
}

fn named_team(id: &str, name: &str, amount: u64) -> Team {
    Team::new(TeamId::new(id), name.to_owned(), policy(amount), 1_000).expect("valid team")
}

#[test]
fn duplicate_team_name_conflicts_without_mutation() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_team(&named_team("red", "Shared", 10))).expect("first team");
    block_on(storage.upsert_team(&named_team("blue", "Blue", 20))).expect("second team");

    let conflict = block_on(storage.upsert_team(&named_team("green", "Shared", 30)))
        .expect_err("duplicate name conflicts");
    assert_eq!(conflict, StorageError::Conflict, "case=duplicate-name");

    // Re-upserting the same team id while keeping its own name succeeds.
    block_on(storage.upsert_team(&named_team("red", "Shared", 99))).expect("same-name update");
    let red = block_on(storage.find_team(&TeamId::new("red")))
        .expect("read")
        .expect("red exists");
    assert_eq!(
        red.policy().get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(99)),
        "case=same-id-update-applied"
    );

    // Renaming onto another team's name conflicts and leaves the team intact.
    let rename = block_on(storage.upsert_team(&named_team("blue", "Shared", 50)))
        .expect_err("rename onto existing name conflicts");
    assert_eq!(rename, StorageError::Conflict, "case=rename-conflict");
    let blue = block_on(storage.find_team(&TeamId::new("blue")))
        .expect("read")
        .expect("blue exists");
    assert_eq!(blue.name(), "Blue", "case=rejected-rename-preserved");
    assert_eq!(
        blue.policy().get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(20)),
        "case=rejected-rename-policy-preserved"
    );
    assert!(
        block_on(storage.find_team(&TeamId::new("green")))
            .expect("read")
            .is_none(),
        "case=rejected-create-stored-nothing"
    );
}
