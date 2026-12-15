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
