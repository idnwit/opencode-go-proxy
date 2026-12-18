//! Cross-store consistency tests: private policies have exactly one source
//! of truth (the QuotaStore port), so member reads and policy reads never
//! disagree.
#![cfg(feature = "sqlite")]

mod util;

use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_storage_contract::{AccountStore, QuotaStore};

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

#[tokio::test]
async fn member_upsert_syncs_carried_policy_into_the_policy_store() {
    let storage = util::storage().await;
    let user = UserId::new("alice");
    storage
        .upsert_member(&member_with_policy("alice", Some(policy(100))))
        .await
        .expect("upsert");

    let stored = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("policy synced into store");
    assert_eq!(finite_total(&stored), 100, "case=store_value");
    let member = storage
        .find_member(&user)
        .await
        .expect("read")
        .expect("member exists");
    assert_eq!(
        finite_total(member.private_policy().expect("member carries policy")),
        100,
        "case=member_view_agrees"
    );
}

#[tokio::test]
async fn upsert_without_policy_preserves_operator_set_policy() {
    // Provisioning upserts are unconditional and always carry no policy;
    // they must never clear an operator-set private policy.
    let storage = util::storage().await;
    let user = UserId::new("alice");
    storage
        .upsert_member(&member_with_policy("alice", None))
        .await
        .expect("upsert");
    storage
        .set_private_policy(&user, Some(policy(100)))
        .await
        .expect("set");
    storage
        .upsert_member(&member_with_policy("alice", None))
        .await
        .expect("re-provision");

    let stored = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("policy survives re-provisioning");
    assert_eq!(finite_total(&stored), 100, "case=policy_retained");
}

#[tokio::test]
async fn cleared_policy_disappears_from_member_reads() {
    let storage = util::storage().await;
    let user = UserId::new("alice");
    storage
        .upsert_member(&member_with_policy("alice", Some(policy(100))))
        .await
        .expect("upsert");
    storage
        .set_private_policy(&user, None)
        .await
        .expect("clear");

    assert!(
        storage.private_policy(&user).await.expect("read").is_none(),
        "case=store_cleared"
    );
    let member = storage
        .find_member(&user)
        .await
        .expect("read")
        .expect("member exists");
    assert!(
        member.private_policy().is_none(),
        "case=member_view_cleared"
    );
}

#[tokio::test]
async fn later_policy_writes_win_in_both_views() {
    let storage = util::storage().await;
    let user = UserId::new("alice");
    storage
        .upsert_member(&member_with_policy("alice", Some(policy(100))))
        .await
        .expect("upsert");
    storage
        .set_private_policy(&user, Some(policy(200)))
        .await
        .expect("operator set");

    let stored = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("policy present");
    assert_eq!(finite_total(&stored), 200, "case=store_shows_latest");
    for member in [
        storage
            .find_member(&user)
            .await
            .expect("read")
            .expect("member exists"),
        storage
            .list_members()
            .await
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

#[tokio::test]
async fn member_upsert_syncs_empty_policy_as_a_present_policy() {
    let storage = util::storage().await;
    let user = UserId::new("alice");
    let empty = QuotaPolicy::empty();
    storage
        .upsert_member(&member_with_policy("alice", Some(empty)))
        .await
        .expect("upsert");

    let stored = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("empty policy is present, not absent");
    assert!(stored.iter().next().is_none(), "case=empty_policy_entries");
    let member = storage
        .find_member(&user)
        .await
        .expect("read")
        .expect("member exists");
    assert!(
        member.private_policy().is_some(),
        "case=member_carries_present_empty_policy"
    );
    assert!(
        member
            .private_policy()
            .expect("policy")
            .iter()
            .next()
            .is_none(),
        "case=member_empty_policy_entries"
    );
}
