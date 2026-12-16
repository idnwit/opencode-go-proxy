//! Cross-store consistency tests: private policies have exactly one source
//! of truth (the QuotaStore port), so member reads and policy reads never
//! disagree.

mod util;

use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_storage_contract::{AccountStore, QuotaStore};
use ocp_storage_inmem::InMemoryStorage;
use util::block_on;

fn policy(amount: u64) -> QuotaPolicy {
    let mut dimensions = std::collections::BTreeMap::new();
    dimensions.insert(Dimension::TokensTotal, QuotaBound::Finite(amount));
    QuotaPolicy::from_dimensions(dimensions)
}

/// Member fixture carrying a private policy, for sync-path tests.
fn member_with_policy(id: &str, policy: Option<QuotaPolicy>) -> Member {
    Member::new(
        UserId::new(id),
        format!("clerk_{id}"),
        format!("{id}@example.com"),
        format!("Member {id}"),
        Role::Member,
        true,
        policy,
    )
    .expect("fixture member is valid")
}

fn finite_total(policy: &QuotaPolicy) -> u64 {
    match policy.get(&Dimension::TokensTotal) {
        Some(QuotaBound::Finite(value)) => value,
        other => panic!("expected finite token bound, got {other:?}"),
    }
}

#[test]
fn member_upsert_syncs_carried_policy_into_the_policy_store() {
    let storage = InMemoryStorage::new();
    let user = UserId::new("alice");
    block_on(storage.upsert_member(&member_with_policy("alice", Some(policy(100)))))
        .expect("upsert");

    let stored = block_on(storage.private_policy(&user))
        .expect("read")
        .expect("policy synced into store");
    assert_eq!(finite_total(&stored), 100, "case=store_value");
    let member = block_on(storage.find_member(&user))
        .expect("read")
        .expect("member exists");
    assert_eq!(
        finite_total(member.private_policy().expect("member carries policy")),
        100,
        "case=member_view_agrees"
    );
}

#[test]
fn upsert_without_policy_preserves_operator_set_policy() {
    // Provisioning upserts are unconditional and always carry no policy;
    // they must never clear an operator-set private policy.
    let storage = InMemoryStorage::new();
    let user = UserId::new("alice");
    block_on(storage.upsert_member(&member_with_policy("alice", None))).expect("upsert");
    block_on(storage.set_private_policy(&user, Some(policy(100)))).expect("set");
    block_on(storage.upsert_member(&member_with_policy("alice", None))).expect("re-provision");

    let stored = block_on(storage.private_policy(&user))
        .expect("read")
        .expect("policy survives re-provisioning");
    assert_eq!(finite_total(&stored), 100, "case=policy_retained");
}

#[test]
fn cleared_policy_disappears_from_member_reads() {
    let storage = InMemoryStorage::new();
    let user = UserId::new("alice");
    block_on(storage.upsert_member(&member_with_policy("alice", Some(policy(100)))))
        .expect("upsert");
    block_on(storage.set_private_policy(&user, None)).expect("clear");

    assert!(
        block_on(storage.private_policy(&user))
            .expect("read")
            .is_none(),
        "case=store_cleared"
    );
    let member = block_on(storage.find_member(&user))
        .expect("read")
        .expect("member exists");
    assert!(
        member.private_policy().is_none(),
        "case=member_view_cleared"
    );
}

#[test]
fn later_policy_writes_win_in_both_views() {
    let storage = InMemoryStorage::new();
    let user = UserId::new("alice");
    block_on(storage.upsert_member(&member_with_policy("alice", Some(policy(100)))))
        .expect("upsert");
    block_on(storage.set_private_policy(&user, Some(policy(200)))).expect("operator set");

    let stored = block_on(storage.private_policy(&user))
        .expect("read")
        .expect("policy present");
    assert_eq!(finite_total(&stored), 200, "case=store_shows_latest");
    for member in [
        block_on(storage.find_member(&user))
            .expect("read")
            .expect("member exists"),
        block_on(storage.list_members())
            .expect("list")
            .into_iter()
            .next()
            .expect("one member"),
    ] {
        assert_eq!(
            finite_total(member.private_policy().expect("member carries policy")),
            200,
            "case=member_views_show_latest"
        );
    }
}
