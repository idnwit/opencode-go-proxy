//! Rule-named tests for runtime key addition and status detail
//! (docs/specs/console/06-key-pool.md actions rule 1).

use crate::tests::{keys, pool3, select_key, session};
use crate::*;
// ---- Runtime key addition ----

#[test]
fn added_key_enters_pool_active_and_joins_round_robin() {
    let mut pool = KeyPool::new(keys(&["a"]));
    pool.add_key(KeyId::new("b")).expect("add key");
    assert_eq!(pool.len(), 2, "case=pool grows");
    // The new key is active and immediately eligible for new sessions.
    let mut picks: Vec<String> = (0..4)
        .map(|i| select_key(&mut pool, &format!("s{i}"), 0))
        .collect();
    picks.sort();
    assert_eq!(picks, ["a", "a", "b", "b"], "case=new key rotates in");
    let status = pool.status(&KeyId::new("b"), 0).expect("status");
    assert_eq!(status.lifecycle(), KeyLifecycle::Active, "case=active");
}

#[test]
fn duplicate_key_addition_is_rejected() {
    let mut pool = KeyPool::new(keys(&["a"]));
    pool.add_key(KeyId::new("b")).expect("first add");
    let error = pool
        .add_key(KeyId::new("b"))
        .expect_err("duplicate rejected");
    assert_eq!(error, KeyPoolError::DuplicateKey, "case=error kind");
    assert_eq!(error.code(), "duplicate_upstream_key", "case=stable code");
    assert_eq!(pool.len(), 2, "case=pool unchanged");
}

#[test]
fn added_key_receives_no_traffic_once_disabled() {
    let mut pool = KeyPool::new(keys(&["a"]));
    pool.add_key(KeyId::new("b")).expect("add key");
    pool.set_enabled(&KeyId::new("b"), false).expect("disable");
    for i in 0..6 {
        assert_eq!(
            select_key(&mut pool, &format!("s{i}"), 0),
            "a",
            "case=disabled key ineligible"
        );
    }
}

#[test]
fn statuses_cover_every_key_with_reason_and_cooldown() {
    let mut pool = pool3();
    let first = select_key(&mut pool, "s1", 0);
    pool.failover(
        &session("s1"),
        &KeyId::new(first),
        FailureKind::InvalidCredential,
        1,
    )
    .expect("failover");
    pool.set_enabled(&KeyId::new("c"), false).expect("manual");
    let statuses = pool.statuses(2);
    assert_eq!(statuses.len(), 3, "case=all keys reported");
    let invalid = &statuses[0];
    assert_eq!(invalid.lifecycle(), KeyLifecycle::Disabled);
    assert_eq!(
        invalid.disabled_reason(),
        Some(DisableReason::InvalidCredential),
        "case=invalid credential reason"
    );
    let manual = &statuses[2];
    assert_eq!(
        manual.disabled_reason(),
        Some(DisableReason::Manual),
        "case=manual reason"
    );

    // A rate-limit cooldown exposes its expiry instant while cooling.
    let mut pool = pool3();
    let first = select_key(&mut pool, "s1", 0);
    pool.failover(
        &session("s1"),
        &KeyId::new(&first),
        FailureKind::RateLimited,
        10,
    )
    .expect("failover");
    let status = pool.status(&KeyId::new(&first), 20).expect("status");
    assert_eq!(status.lifecycle(), KeyLifecycle::Cooldown);
    assert_eq!(
        status.cooldown_until_unix(),
        Some(10 + RATE_LIMIT_COOLDOWN_SECS),
        "case=cooldown until exposed"
    );
    // After expiry the lifecycle is active and carries no cooldown instant.
    let status = pool
        .status(&KeyId::new(&first), 10 + RATE_LIMIT_COOLDOWN_SECS)
        .expect("status");
    assert_eq!(status.lifecycle(), KeyLifecycle::Active, "case=expired");
    assert_eq!(status.cooldown_until_unix(), None, "case=no stale until");
}

// ---- Late failures of in-flight requests ----

fn fail(pool: &mut KeyPool, failure: FailureKind, now: u64) {
    pool.failover(&session("late"), &KeyId::new("a"), failure, now)
        .expect("another key stays eligible");
}

#[test]
fn late_failure_never_shortens_a_cooldown() {
    // (first failure, second failure, second instant, wanted expiry)
    let cases = [
        (FailureKind::RateLimited, FailureKind::ServerError, 10, 300),
        (FailureKind::RateLimited, FailureKind::Network, 10, 300),
        (FailureKind::ServerError, FailureKind::RateLimited, 10, 310),
        (FailureKind::RateLimited, FailureKind::ServerError, 250, 310),
        (FailureKind::RateLimited, FailureKind::ServerError, 400, 460),
    ];
    for (first, second, at, want) in cases {
        let mut pool = pool3();
        fail(&mut pool, first, 0);
        fail(&mut pool, second, at);
        let status = pool.status(&KeyId::new("a"), at).expect("status");
        assert_eq!(
            status.cooldown_until_unix(),
            Some(want),
            "case={first:?}->{second:?}@{at}"
        );
    }
}

#[test]
fn late_failure_never_revives_or_relabels_a_disabled_key() {
    let failures = [
        FailureKind::RateLimited,
        FailureKind::ServerError,
        FailureKind::Network,
        FailureKind::InvalidCredential,
    ];
    for reason in [DisableReason::Manual, DisableReason::InvalidCredential] {
        for failure in failures {
            let mut pool = pool3();
            let key = KeyId::new("a");
            match reason {
                DisableReason::Manual => pool.set_enabled(&key, false).expect("disable"),
                DisableReason::InvalidCredential => {
                    fail(&mut pool, FailureKind::InvalidCredential, 0);
                }
            }
            fail(&mut pool, failure, 10);
            // Past every cooldown: a disable never expires with time.
            let status = pool.status(&key, 10_000).expect("status");
            assert_eq!(
                status.lifecycle(),
                KeyLifecycle::Disabled,
                "case={reason:?}+{failure:?}"
            );
            assert_eq!(
                status.disabled_reason(),
                Some(reason),
                "case={reason:?}+{failure:?}"
            );
        }
    }
}

#[test]
fn invalid_credential_still_disables_a_cooling_key() {
    let mut pool = pool3();
    fail(&mut pool, FailureKind::RateLimited, 0);
    fail(&mut pool, FailureKind::InvalidCredential, 10);
    let status = pool.status(&KeyId::new("a"), 10).expect("status");
    assert_eq!(
        status.disabled_reason(),
        Some(DisableReason::InvalidCredential)
    );
    assert_eq!(status.invalid_credential_observed_at_unix(), Some(10));
}
