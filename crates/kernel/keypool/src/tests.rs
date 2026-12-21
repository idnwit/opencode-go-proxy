//! Rule-named tests for the key-pool state machine (docs/specs/core/02-key-pool.md).

use crate::*;

pub(crate) fn keys(names: &[&str]) -> Vec<KeyId> {
    names.iter().map(|n| KeyId::new(*n)).collect()
}

pub(crate) fn pool3() -> KeyPool {
    KeyPool::new(keys(&["a", "b", "c"]))
}

pub(crate) fn session(name: &str) -> SessionId {
    SessionId::new(name)
}

pub(crate) fn select_key(pool: &mut KeyPool, sess: &str, now: u64) -> String {
    pool.select(&session(sess), now)
        .expect("select")
        .key_id()
        .as_str()
        .to_owned()
}

// ---- Round-robin selection ----

#[test]
fn new_sessions_rotate_round_robin_in_order() {
    let mut pool = pool3();
    assert_eq!(select_key(&mut pool, "s1", 0), "a");
    assert_eq!(select_key(&mut pool, "s2", 0), "b");
    assert_eq!(select_key(&mut pool, "s3", 0), "c");
    assert_eq!(select_key(&mut pool, "s4", 0), "a");
}

#[test]
fn round_robin_is_fair_over_many_sessions() {
    let mut pool = pool3();
    let mut counts = [0usize; 3];
    for i in 0..99 {
        let name = format!("s{i}");
        let got = select_key(&mut pool, &name, 0);
        let idx = match got.as_str() {
            "a" => 0,
            "b" => 1,
            "c" => 2,
            other => panic!("unexpected key {other}"),
        };
        counts[idx] += 1;
    }
    assert_eq!(counts, [33, 33, 33], "fair rotation");
}

// ---- Stickiness ----

#[test]
fn sticky_session_reuses_same_key_without_advancing_rotation() {
    let mut pool = pool3();
    let first = select_key(&mut pool, "s1", 0);
    for t in 1..10 {
        assert_eq!(select_key(&mut pool, "s1", t), first, "sticky at t={t}");
    }
    // A different session continues round-robin where the first pick left off.
    assert_eq!(select_key(&mut pool, "s2", 10), "b");
}

#[test]
fn one_session_maps_to_at_most_one_key_at_a_time() {
    let mut pool = pool3();
    let first = select_key(&mut pool, "s1", 0);
    let moved = pool
        .failover(
            &session("s1"),
            &KeyId::new(first.clone()),
            FailureKind::RateLimited,
            1,
        )
        .expect("failover")
        .key_id()
        .as_str()
        .to_owned();
    assert_ne!(first, moved);
    for t in 2..10 {
        assert_eq!(
            select_key(&mut pool, "s1", t),
            moved,
            "single mapping after failover"
        );
    }
}

#[test]
fn sticky_mapping_expires_after_ttl_without_requests() {
    let mut pool = pool3();
    assert_eq!(select_key(&mut pool, "s1", 0), "a");
    // Still sticky just inside the TTL.
    assert_eq!(
        select_key(&mut pool, "s1", STICKY_SESSION_TTL_SECS - 1),
        "a"
    );
    // One full TTL after the last touch, the mapping is gone and RR picks next.
    let t = (STICKY_SESSION_TTL_SECS - 1) + STICKY_SESSION_TTL_SECS;
    assert_eq!(select_key(&mut pool, "s1", t), "b");
}

#[test]
fn sticky_refreshes_last_seen_on_each_request() {
    let mut pool = pool3();
    assert_eq!(select_key(&mut pool, "s1", 0), "a");
    // Keep touching just before expiry; never lapses.
    let mut t = 0;
    for _ in 0..5 {
        t += STICKY_SESSION_TTL_SECS - 1;
        assert_eq!(select_key(&mut pool, "s1", t), "a", "refreshed at {t}");
    }
}

#[test]
fn sticky_key_in_cooldown_rebinds_to_active_key() {
    let mut pool = pool3();
    assert_eq!(select_key(&mut pool, "s1", 0), "a");
    assert_eq!(select_key(&mut pool, "s2", 0), "b");
    // Knock key a into cooldown via an unrelated failover report.
    pool.failover(
        &session("sx"),
        &KeyId::new("a"),
        FailureKind::RateLimited,
        1,
    )
    .expect("failover");
    // s1's sticky key is in cooldown: select must rebind to an active key.
    let rebound = select_key(&mut pool, "s1", 2);
    assert_ne!(rebound, "a", "must not select cooling key");
    // And the new mapping sticks.
    assert_eq!(select_key(&mut pool, "s1", 3), rebound);
}

// ---- Failover and cooldowns ----

#[test]
fn failover_restickies_session_to_next_active_key_immediately() {
    let mut pool = pool3();
    assert_eq!(select_key(&mut pool, "s1", 0), "a");
    let sel = pool
        .failover(
            &session("s1"),
            &KeyId::new("a"),
            FailureKind::RateLimited,
            1,
        )
        .expect("failover");
    assert!(sel.failover(), "flagged as failover");
    assert_eq!(sel.key_id().as_str(), "b");
    assert_eq!(
        select_key(&mut pool, "s1", 2),
        "b",
        "sticky moved immediately"
    );
}

#[test]
fn rate_limit_cooldown_last_300_seconds() {
    let mut pool = pool3();
    pool.failover(
        &session("sx"),
        &KeyId::new("a"),
        FailureKind::RateLimited,
        100,
    )
    .expect("failover");
    let during = pool
        .status(&KeyId::new("a"), 100 + RATE_LIMIT_COOLDOWN_SECS - 1)
        .expect("status");
    assert_eq!(
        during.lifecycle(),
        KeyLifecycle::Cooldown,
        "still cooling at +299"
    );
    let after = pool
        .status(&KeyId::new("a"), 100 + RATE_LIMIT_COOLDOWN_SECS)
        .expect("status");
    assert_eq!(
        after.lifecycle(),
        KeyLifecycle::Active,
        "active again at +300"
    );
}

#[test]
fn server_error_cooldown_last_60_seconds() {
    let mut pool = pool3();
    pool.failover(
        &session("sx"),
        &KeyId::new("a"),
        FailureKind::ServerError,
        100,
    )
    .expect("failover");
    let during = pool.status(&KeyId::new("a"), 159).expect("status");
    assert_eq!(during.lifecycle(), KeyLifecycle::Cooldown);
    let after = pool.status(&KeyId::new("a"), 160).expect("status");
    assert_eq!(after.lifecycle(), KeyLifecycle::Active);
}

#[test]
fn network_error_cooldown_last_60_seconds() {
    let mut pool = pool3();
    pool.failover(&session("sx"), &KeyId::new("a"), FailureKind::Network, 0)
        .expect("failover");
    assert_eq!(
        pool.status(&KeyId::new("a"), FAILURE_COOLDOWN_SECS - 1)
            .expect("status")
            .lifecycle(),
        KeyLifecycle::Cooldown
    );
    assert_eq!(
        pool.status(&KeyId::new("a"), FAILURE_COOLDOWN_SECS)
            .expect("status")
            .lifecycle(),
        KeyLifecycle::Active
    );
}

#[test]
fn cooling_key_receives_no_new_sessions_until_expiry() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.failover(
        &session("sx"),
        &KeyId::new("a"),
        FailureKind::ServerError,
        0,
    )
    .expect("failover");
    for i in 0..5 {
        let name = format!("n{i}");
        assert_eq!(select_key(&mut pool, &name, 1), "b", "cooling key skipped");
    }
    // After expiry, rotation uses both keys again.
    let seen: Vec<String> = (0..4)
        .map(|i| select_key(&mut pool, &format!("post{i}"), FAILURE_COOLDOWN_SECS + 1))
        .collect();
    assert!(
        seen.iter().any(|k| k == "a"),
        "key a back in rotation: {seen:?}"
    );
}

#[test]
fn invalid_credential_disables_key_until_admin_enables() {
    let mut pool = pool3();
    pool.failover(
        &session("sx"),
        &KeyId::new("a"),
        FailureKind::InvalidCredential,
        0,
    )
    .expect("failover");
    assert_eq!(
        pool.status(&KeyId::new("a"), 999_999)
            .expect("status")
            .lifecycle(),
        KeyLifecycle::Disabled,
        "never recovers on its own"
    );
    for i in 0..6 {
        assert_ne!(select_key(&mut pool, &format!("s{i}"), 1), "a");
    }
    pool.set_enabled(&KeyId::new("a"), true).expect("enable");
    assert_eq!(
        pool.status(&KeyId::new("a"), 1_000_000)
            .expect("status")
            .lifecycle(),
        KeyLifecycle::Active
    );
}

#[test]
fn clear_invalid_credential_recovers_only_credential_latch() {
    let mut pool = pool3();
    pool.failover(
        &session("sx"),
        &KeyId::new("a"),
        FailureKind::InvalidCredential,
        42,
    )
    .expect("failover");
    let status = pool.status(&KeyId::new("a"), 43).expect("status");
    assert_eq!(
        status.invalid_credential_observed_at_unix(),
        Some(42),
        "case=observation-retained"
    );
    pool.clear_invalid_credential(&KeyId::new("a"))
        .expect("clear");
    assert_eq!(
        pool.status(&KeyId::new("a"), 43)
            .expect("status")
            .lifecycle(),
        KeyLifecycle::Active,
        "case=latch-cleared"
    );
    // Repeated recovery signals are idempotent and never alter manual state.
    pool.clear_invalid_credential(&KeyId::new("a"))
        .expect("clear again");
    pool.set_enabled(&KeyId::new("b"), false).expect("manual");
    pool.clear_invalid_credential(&KeyId::new("b"))
        .expect("manual untouched");
    assert_eq!(
        pool.status(&KeyId::new("b"), 43)
            .expect("status")
            .disabled_reason(),
        Some(DisableReason::Manual),
        "case=manual-disable-untouched"
    );
}

// ---- Admin enable/disable ----

#[test]
fn disabled_key_receives_no_traffic() {
    let mut pool = pool3();
    pool.set_enabled(&KeyId::new("a"), false).expect("disable");
    assert_eq!(
        pool.status(&KeyId::new("a"), 0)
            .expect("status")
            .lifecycle(),
        KeyLifecycle::Disabled
    );
    for i in 0..8 {
        assert_ne!(select_key(&mut pool, &format!("s{i}"), 0), "a");
    }
}

#[test]
fn admin_enable_restores_disabled_key_to_rotation() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.set_enabled(&KeyId::new("a"), false).expect("disable");
    pool.set_enabled(&KeyId::new("a"), true).expect("enable");
    let seen: Vec<String> = (0..4)
        .map(|i| select_key(&mut pool, &format!("s{i}"), 0))
        .collect();
    assert!(seen.iter().any(|k| k == "a"), "key a in rotation: {seen:?}");
}

// ---- Exhaustion ----

#[test]
fn pool_exhausted_when_no_keys_configured() {
    let mut pool = KeyPool::new(vec![]);
    assert_eq!(
        pool.select(&session("s1"), 0).expect_err("empty pool"),
        KeyPoolError::PoolExhausted
    );
}

#[test]
fn pool_exhausted_when_all_keys_ineligible() {
    let mut pool = KeyPool::new(keys(&["a"]));
    pool.set_enabled(&KeyId::new("a"), false).expect("disable");
    assert_eq!(
        pool.select(&session("s1"), 0).expect_err("all disabled"),
        KeyPoolError::PoolExhausted
    );
}

#[test]
fn failover_marks_failure_even_when_pool_exhausted() {
    let mut pool = KeyPool::new(keys(&["a"]));
    let err = pool
        .failover(
            &session("s1"),
            &KeyId::new("a"),
            FailureKind::RateLimited,
            0,
        )
        .expect_err("no other key");
    assert_eq!(err, KeyPoolError::PoolExhausted);
    // The failure state was still recorded.
    assert_eq!(
        pool.status(&KeyId::new("a"), 1)
            .expect("status")
            .lifecycle(),
        KeyLifecycle::Cooldown
    );
}

// ---- Quota awareness ----

fn metered(status: MeterStatus, observed_at: u64) -> UpstreamMeters {
    let snap = MeterSnapshot::new(status, 100, 0, observed_at);
    UpstreamMeters::new(Some(snap.clone()), None, Some(snap))
}

#[test]
fn round_robin_skips_rate_limited_meter() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.update_meters(&KeyId::new("a"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    for i in 0..4 {
        assert_eq!(
            select_key(&mut pool, &format!("s{i}"), 1),
            "b",
            "metered key skipped"
        );
    }
}

#[test]
fn meter_older_than_600_seconds_is_stale_and_ignored() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.update_meters(&KeyId::new("a"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    let now = 601;
    let seen: Vec<String> = (0..4)
        .map(|i| select_key(&mut pool, &format!("s{i}"), now))
        .collect();
    assert!(
        seen.iter().any(|k| k == "a"),
        "stale meter ignored: {seen:?}"
    );
}

#[test]
fn healthy_meter_does_not_skip_key() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.update_meters(&KeyId::new("a"), metered(MeterStatus::Ok, 0))
        .expect("meters");
    assert_eq!(select_key(&mut pool, "s1", 1), "a");
}

#[test]
fn allow_rate_limited_fallback_prefers_healthy_key_over_rate_limited_key() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.update_meters(&KeyId::new("a"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    for i in 0..4 {
        let got = pool
            .select_with_policy(
                &session(&format!("s{i}")),
                MeterPolicy::AllowRateLimitedFallback,
                1,
            )
            .expect("select")
            .key_id()
            .as_str()
            .to_owned();
        assert_eq!(got, "b", "healthy key preferred over rate-limited key");
    }
}

#[test]
fn allow_rate_limited_fallback_uses_active_rate_limited_key_when_all_active_rate_limited() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.update_meters(&KeyId::new("a"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    pool.update_meters(&KeyId::new("b"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    // Strict rejects both.
    assert_eq!(
        pool.select_with_policy(&session("strict"), MeterPolicy::Strict, 1)
            .expect_err("strict exhausted"),
        KeyPoolError::PoolExhausted
    );
    // AllowRateLimitedFallback rotates across Active rate-limited keys.
    let first = pool
        .select_with_policy(&session("s1"), MeterPolicy::AllowRateLimitedFallback, 1)
        .expect("fallback 1")
        .key_id()
        .as_str()
        .to_owned();
    let second = pool
        .select_with_policy(&session("s2"), MeterPolicy::AllowRateLimitedFallback, 1)
        .expect("fallback 2")
        .key_id()
        .as_str()
        .to_owned();
    assert_eq!(first, "a");
    assert_eq!(second, "b");
}

#[test]
fn allow_rate_limited_fallback_excludes_disabled_and_cooldown_keys() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.set_enabled(&KeyId::new("a"), false).expect("disable");
    pool.failover(
        &session("init"),
        &KeyId::new("b"),
        FailureKind::RateLimited,
        0,
    )
    .expect_err("no other active key");
    assert_eq!(
        pool.select_with_policy(&session("s1"), MeterPolicy::AllowRateLimitedFallback, 1)
            .expect_err("disabled and cooldown excluded"),
        KeyPoolError::PoolExhausted
    );
}

#[test]
fn has_eligible_mirrors_selection_search_space() {
    let empty = KeyPool::new(Vec::new());
    assert!(!empty.has_eligible(MeterPolicy::Strict, 1), "case=empty");

    let mut pool = KeyPool::new(keys(&["a", "b"]));
    assert!(
        pool.has_eligible(MeterPolicy::Strict, 1),
        "case=both-active"
    );
    pool.update_meters(&KeyId::new("a"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    assert!(
        pool.has_eligible(MeterPolicy::Strict, 1),
        "case=one-metered-one-active"
    );
    pool.update_meters(&KeyId::new("b"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    assert!(
        !pool.has_eligible(MeterPolicy::Strict, 1),
        "case=strict-excludes-rate-limited"
    );
    assert!(
        pool.has_eligible(MeterPolicy::AllowRateLimitedFallback, 1),
        "case=fallback-allows-rate-limited-active"
    );
    for key in ["a", "b"] {
        pool.set_free_models_enabled(&KeyId::new(key), false)
            .expect("free models");
    }
    assert!(
        !pool.has_eligible(MeterPolicy::AllowRateLimitedFallback, 1),
        "case=fallback-respects-free-models"
    );
    pool.set_enabled(&KeyId::new("a"), false).expect("disable");
    pool.failover(
        &session("init"),
        &KeyId::new("b"),
        FailureKind::RateLimited,
        0,
    )
    .expect_err("no other active key");
    assert!(
        !pool.has_eligible(MeterPolicy::AllowRateLimitedFallback, 1),
        "case=disabled-and-cooldown-excluded"
    );
    assert!(
        pool.has_eligible(MeterPolicy::Strict, 601),
        "case=cooldown-expiry-and-stale-meters-restore"
    );
    // The console's pill predicate and the proxy's selection predicate are the
    // same function; status snapshots must never disagree with the pool.
    for (policy, now) in [
        (MeterPolicy::Strict, 1),
        (MeterPolicy::AllowRateLimitedFallback, 1),
        (MeterPolicy::Strict, 601),
        (MeterPolicy::AllowRateLimitedFallback, 601),
    ] {
        let statuses = pool.statuses(now);
        assert_eq!(
            statuses
                .iter()
                .any(|status| status_eligible(status, policy, now)),
            pool.has_eligible(policy, now),
            "case=shared-predicate policy={policy:?} now={now}"
        );
    }
}

#[test]
fn allow_rate_limited_fallback_keeps_sticky_active_and_rebinds_ineligible() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    // Bind s1 to "a".
    let first = pool
        .select_with_policy(&session("s1"), MeterPolicy::AllowRateLimitedFallback, 0)
        .expect("initial")
        .key_id()
        .as_str()
        .to_owned();
    assert_eq!(first, "a");
    // Mark "a" rate-limited via meter; "a" is still Active, so sticky stays on "a".
    pool.update_meters(&KeyId::new("a"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    let sticky = pool
        .select_with_policy(&session("s1"), MeterPolicy::AllowRateLimitedFallback, 1)
        .expect("sticky active")
        .key_id()
        .as_str()
        .to_owned();
    assert_eq!(sticky, "a");
    // Disable "a": sticky must rebind to "b".
    pool.set_enabled(&KeyId::new("a"), false).expect("disable");
    let rebound = pool
        .select_with_policy(&session("s1"), MeterPolicy::AllowRateLimitedFallback, 2)
        .expect("rebind")
        .key_id()
        .as_str()
        .to_owned();
    assert_eq!(rebound, "b");
}

#[test]
fn allow_rate_limited_fallback_failover_falls_back_to_active_rate_limited_key() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    pool.update_meters(&KeyId::new("b"), metered(MeterStatus::RateLimited, 0))
        .expect("meters");
    let sel = pool
        .failover_with_policy(
            &session("s1"),
            &KeyId::new("a"),
            FailureKind::ServerError,
            MeterPolicy::AllowRateLimitedFallback,
            1,
        )
        .expect("failover fallback");
    assert_eq!(sel.key_id().as_str(), "b");
    assert!(sel.failover());
}

#[test]
fn free_models_disabled_skips_key_under_fallback_but_not_strict() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    assert!(
        pool.status(&KeyId::new("a"), 0)
            .expect("status")
            .free_models_enabled()
    );

    pool.set_free_models_enabled(&KeyId::new("a"), false)
        .expect("disable free models");
    assert!(
        !pool
            .status(&KeyId::new("a"), 0)
            .expect("status")
            .free_models_enabled()
    );

    // Under AllowRateLimitedFallback, "a" is skipped even though it is Active
    // and non-rate-limited.
    let free_pick = pool
        .select_with_policy(&session("free-1"), MeterPolicy::AllowRateLimitedFallback, 0)
        .expect("select free");
    assert_eq!(free_pick.key_id().as_str(), "b");

    // Under Strict (paid models), "a" is still selected normally.
    let strict_pick = pool
        .select_with_policy(&session("paid-1"), MeterPolicy::Strict, 0)
        .expect("select strict");
    assert_eq!(strict_pick.key_id().as_str(), "a");

    // Disabling free models on the remaining key too exhausts AllowRateLimitedFallback,
    // even when both keys are Active (and even if rate-limited fallback would otherwise apply),
    // while Strict still succeeds.
    pool.set_free_models_enabled(&KeyId::new("b"), false)
        .expect("disable free models on b");
    let exhausted = pool
        .select_with_policy(&session("free-2"), MeterPolicy::AllowRateLimitedFallback, 0)
        .expect_err("exhausted for free models");
    assert_eq!(exhausted, KeyPoolError::PoolExhausted);

    let strict_still_ok = pool
        .select_with_policy(&session("paid-2"), MeterPolicy::Strict, 0)
        .expect("strict still selects");
    assert_eq!(strict_still_ok.key_id().as_str(), "b");
}

#[test]
fn free_models_disabled_rebinds_sticky_session_under_fallback() {
    let mut pool = KeyPool::new(keys(&["a", "b"]));
    let initial = pool
        .select_with_policy(&session("s1"), MeterPolicy::AllowRateLimitedFallback, 0)
        .expect("initial");
    assert_eq!(initial.key_id().as_str(), "a");

    // Toggling free_models_enabled to false on "a" must rebind s1 on the next
    // AllowRateLimitedFallback selection.
    pool.set_free_models_enabled(&KeyId::new("a"), false)
        .expect("disable free models");
    let rebound = pool
        .select_with_policy(&session("s1"), MeterPolicy::AllowRateLimitedFallback, 1)
        .expect("rebind");
    assert_eq!(rebound.key_id().as_str(), "b");
}

// ---- Unknown keys and error codes ----

#[test]
fn unknown_key_operations_error() {
    let mut pool = pool3();
    let unknown = KeyId::new("nope");
    assert_eq!(
        pool.failover(&session("s"), &unknown, FailureKind::Network, 0)
            .expect_err("failover"),
        KeyPoolError::UnknownKey
    );
    assert_eq!(
        pool.update_meters(&unknown, metered(MeterStatus::Ok, 0))
            .expect_err("meters"),
        KeyPoolError::UnknownKey
    );
    assert_eq!(
        pool.set_enabled(&unknown, false).expect_err("enable"),
        KeyPoolError::UnknownKey
    );
    assert_eq!(
        pool.status(&unknown, 0).expect_err("status"),
        KeyPoolError::UnknownKey
    );
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(KeyPoolError::PoolExhausted.code(), "pool_exhausted");
    assert_eq!(KeyPoolError::UnknownKey.code(), "unknown_upstream_key");
}

// ---- Status reporting ----

#[test]
fn status_reports_sticky_session_count() {
    let mut pool = pool3();
    select_key(&mut pool, "s1", 0);
    select_key(&mut pool, "s2", 0);
    select_key(&mut pool, "s3", 0);
    let a = pool.status(&KeyId::new("a"), 1).expect("status");
    assert_eq!(a.sticky_sessions(), 1, "one sticky on key a");
    // After expiry, the count drops.
    let a = pool
        .status(&KeyId::new("a"), STICKY_SESSION_TTL_SECS + 1)
        .expect("status");
    assert_eq!(a.sticky_sessions(), 0, "expired stickies not counted");
}

#[test]
fn key_selection_reports_failover_flag() {
    let mut pool = pool3();
    let first = pool.select(&session("s1"), 0).expect("select");
    assert!(!first.failover(), "plain select is not a failover");
}

// ---- Sticky map bounds ----

fn sticky_total(pool: &KeyPool, now: u64) -> usize {
    ["a", "b", "c"]
        .iter()
        .map(|k| {
            pool.status(&KeyId::new(*k), now)
                .expect("status")
                .sticky_sessions()
        })
        .sum()
}

#[test]
fn sticky_map_is_bounded_at_max_sessions() {
    let mut pool = pool3();
    for i in 0..MAX_STICKY_SESSIONS {
        let name = format!("flood-{i}");
        select_key(&mut pool, &name, 0);
    }
    assert_eq!(sticky_total(&pool, 0), MAX_STICKY_SESSIONS);
    // One more live session cannot grow the map past the bound: the stalest
    // live mapping is evicted to make room.
    select_key(&mut pool, "overflow", 1);
    assert_eq!(
        sticky_total(&pool, 1),
        MAX_STICKY_SESSIONS,
        "map must stay bounded"
    );
}

#[test]
fn sticky_eviction_removes_the_stalest_mapping() {
    let mut pool = pool3();
    // The victim is uniquely oldest: bound at t=0, everything else at t=1.
    select_key(&mut pool, "victim", 0);
    for i in 0..MAX_STICKY_SESSIONS - 1 {
        let name = format!("flood-{i}");
        select_key(&mut pool, &name, 1);
    }
    select_key(&mut pool, "overflow", 2);
    // The victim's mapping is gone: reselecting it does not reuse its
    // original key binding, it rebinds wherever round-robin now stands.
    let rebound = select_key(&mut pool, "victim", 3);
    assert_eq!(
        select_key(&mut pool, "victim", 4),
        rebound,
        "rebound sticks"
    );
    // A session flooded in later kept its original mapping.
    let survivor = select_key(&mut pool, "flood-1", 5);
    assert_eq!(
        survivor,
        select_key(&mut pool, "flood-1", 6),
        "survivor mapping sticky"
    );
}

#[test]
fn expired_mappings_are_swept_before_any_eviction() {
    let mut pool = pool3();
    for i in 0..MAX_STICKY_SESSIONS {
        let name = format!("stale-{i}");
        select_key(&mut pool, &name, 0);
    }
    // Everything is expired now: inserting one session must sweep rather
    // than evict a live mapping.
    let now = STICKY_SESSION_TTL_SECS + 1;
    select_key(&mut pool, "fresh", now);
    assert_eq!(sticky_total(&pool, now), 1, "expired mappings swept");
}

// ---- Removal (docs/specs/core/06-account-service.md pool-sync rule 3) ----

#[test]
fn remove_key_drops_it_from_selection() {
    let mut pool = pool3();
    pool.remove_key(&KeyId::new("b")).expect("remove");
    assert_eq!(pool.len(), 2, "case=len");
    for i in 0..6 {
        let picked = select_key(&mut pool, &format!("s{i}"), 0);
        assert_ne!(picked, "b", "case=removed never selected");
    }
}

#[test]
fn remove_unknown_key_is_unknown_key_error() {
    let mut pool = pool3();
    let result = pool.remove_key(&KeyId::new("zz"));
    assert!(
        matches!(result, Err(KeyPoolError::UnknownKey)),
        "case=unknown"
    );
}

#[test]
fn sticky_mapping_to_removed_key_rebinds_on_next_request() {
    let mut pool = pool3();
    let bound = select_key(&mut pool, "sticky", 0);
    pool.remove_key(&KeyId::new(&bound)).expect("remove");
    let rebound = select_key(&mut pool, "sticky", 1);
    assert_ne!(rebound, bound, "case=rebound away from removed key");
    assert_eq!(
        rebound,
        select_key(&mut pool, "sticky", 2),
        "case=rebind sticks"
    );
}

#[test]
fn surviving_sticky_mappings_keep_affinity_after_removal() {
    let mut pool = pool3();
    // Pin sessions to every key, then remove one and verify survivors.
    let bind_a = select_key(&mut pool, "sa", 0);
    let bind_b = select_key(&mut pool, "sb", 0);
    let bind_c = select_key(&mut pool, "sc", 0);
    let victim = bind_b.clone();
    pool.remove_key(&KeyId::new(&victim)).expect("remove");
    for (sess, bound) in [("sa", bind_a), ("sb", bind_b), ("sc", bind_c)] {
        if bound == victim {
            continue;
        }
        assert_eq!(
            select_key(&mut pool, sess, 1),
            bound,
            "case={sess} keeps affinity"
        );
    }
}

#[test]
fn removing_every_key_exhausts_the_pool() {
    let mut pool = pool3();
    for key in ["a", "b", "c"] {
        pool.remove_key(&KeyId::new(key)).expect("remove");
    }
    assert!(pool.is_empty(), "case=empty");
    let result = pool.select(&session("s"), 0);
    assert!(
        matches!(result, Err(KeyPoolError::PoolExhausted)),
        "case=exhausted"
    );
}

#[test]
fn availability_excludes_only_fresh_negative_evidence() {
    let key = KeyId::new("a");
    let mut pool = KeyPool::new(vec![key.clone()]);
    assert!(pool.select(&session("unknown"), 100).is_ok());
    let snapshot = crate::AvailabilitySnapshot {
        available: false,
        observed_at_unix: 100,
        balances: vec![],
    };
    pool.update_meters(
        &key,
        crate::UpstreamMeters::new(None, None, None).with_availability(Some(snapshot)),
    )
    .unwrap();
    assert!(matches!(
        pool.select(&session("fresh"), 100),
        Err(KeyPoolError::PoolExhausted)
    ));
    assert!(matches!(
        pool.select_with_policy(
            &session("free"),
            crate::MeterPolicy::AllowRateLimitedFallback,
            100
        ),
        Err(KeyPoolError::PoolExhausted)
    ));
    assert!(pool.select(&session("stale"), 700).is_ok());
    let snapshot = crate::AvailabilitySnapshot {
        available: true,
        observed_at_unix: 701,
        balances: vec![],
    };
    pool.update_meters(
        &key,
        crate::UpstreamMeters::new(None, None, None).with_availability(Some(snapshot)),
    )
    .unwrap();
    assert!(pool.select(&session("refilled"), 701).is_ok());
}

#[test]
fn catalog_unknown_permits_while_known_empty_excludes() {
    use std::collections::BTreeSet;

    let empty = BTreeSet::new();
    assert!(catalog_permits(None, "x"), "case=unknown-never-excludes");
    assert!(
        !catalog_permits(Some(&empty), "x"),
        "case=known-empty-excludes"
    );
    let known = BTreeSet::from(["x".to_owned()]);
    assert!(catalog_permits(Some(&known), "x"), "case=listed");
    assert!(!catalog_permits(Some(&known), "y"), "case=missing");
}
