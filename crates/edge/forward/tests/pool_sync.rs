//! Pool-sync reconciliation and meter-polling tests:
//! `docs/specs/core/06-account-service.md` pool-sync rules 3, 5, 6 — the
//! runtime pool converges to the authoritative set, cause-disabled applies as
//! disabled until told otherwise, removal fails sticky sessions over, and the
//! proxy-owned meter poll pushes upstream observations into selection.

mod fakes;

use std::collections::HashSet;
use std::sync::Arc;

use fakes::{FakeUpstream, NOW_MS, Script, fixed_clock, id_gen, seed_storage};
use ocp_edge_api::{ErrorCode, InferenceExchange, InferenceHandler};
use ocp_edge_forward::{
    Forwarder, LocalValidate, ReconcileOp, StorageKeyMaterial, reconcile_ops, runtime_report,
};
use ocp_internal_api::{
    AuthoritativeKeyWire, DisableCauseWire, FailureClassWire, KeyMaterial, MeterStatusWire,
};
use ocp_kernel_keypool::{
    DisableReason, FailureKind, KeyId, KeyLifecycle, KeyPool, KeyStatus, SessionId,
};
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_inmem::InMemoryStorage;

fn forwarder(
    upstream: FakeUpstream,
    storage: Arc<InMemoryStorage>,
    keypool: KeyPool,
) -> Forwarder<FakeUpstream, LocalValidate<InMemoryStorage>, StorageKeyMaterial<InMemoryStorage>> {
    let sink = ocp_edge_forward::spawn_usage_sink(&storage);
    Forwarder::new(
        upstream,
        LocalValidate::new(Arc::clone(&storage)),
        StorageKeyMaterial::new(Arc::clone(&storage)),
        keypool,
        IngressRewriteConfig::new(String::new(), "opencode-go-proxy/0.1".to_owned(), true),
        fakes::test_usage_extension(),
        fixed_clock(),
        id_gen(),
        sink,
    )
}

fn now_secs() -> u64 {
    NOW_MS / 1_000
}

fn authoritative(id: &str, enabled: bool, cause: Option<DisableCauseWire>) -> AuthoritativeKeyWire {
    AuthoritativeKeyWire::new(
        id.to_owned(),
        KeyMaterial::new(format!("sk-{id}")),
        enabled,
        cause,
    )
}

fn status_of(pool: &KeyPool, id: &str) -> KeyStatus {
    pool.status(&KeyId::new(id), now_secs()).expect("known key")
}

// ---- reconcile_ops pure decisions ----

#[test]
fn unknown_authoritative_key_is_added() {
    let pool = KeyPool::new(vec![]);
    let ops = reconcile_ops(
        &pool.statuses(now_secs()),
        &[authoritative("k1", true, None)],
    );
    assert_eq!(ops, vec![ReconcileOp::Add(KeyId::new("k1"))], "case=add");
}

#[test]
fn disabled_authoritative_key_is_added_then_disabled() {
    let pool = KeyPool::new(vec![]);
    let ops = reconcile_ops(
        &pool.statuses(now_secs()),
        &[authoritative("k1", false, Some(DisableCauseWire::Manual))],
    );
    assert_eq!(
        ops,
        vec![
            ReconcileOp::Add(KeyId::new("k1")),
            ReconcileOp::SetEnabled(KeyId::new("k1"), false),
        ],
        "case=add-disabled"
    );
}

#[test]
fn runtime_keys_absent_from_authoritative_set_are_removed() {
    let pool = KeyPool::new(vec![KeyId::new("gone"), KeyId::new("kept")]);
    let ops = reconcile_ops(
        &pool.statuses(now_secs()),
        &[authoritative("kept", true, None)],
    );
    assert_eq!(
        ops,
        vec![ReconcileOp::Remove(KeyId::new("gone"))],
        "case=remove"
    );
}

#[test]
fn invalid_credential_cause_applies_as_disabled() {
    let pool = KeyPool::new(vec![KeyId::new("k1")]);
    let ops = reconcile_ops(
        &pool.statuses(now_secs()),
        // The service still carries enabled=true material-wise but the cause
        // latch forces disabled: spec rule 5.
        &[authoritative(
            "k1",
            true,
            Some(DisableCauseWire::InvalidCredential),
        )],
    );
    assert_eq!(
        ops,
        vec![ReconcileOp::SetEnabled(KeyId::new("k1"), false)],
        "case=cause-latch"
    );
}

#[test]
fn authoritative_enable_resurrects_manually_disabled_key() {
    let mut pool = KeyPool::new(vec![KeyId::new("k1")]);
    pool.set_enabled(&KeyId::new("k1"), false).expect("disable");
    let ops = reconcile_ops(
        &pool.statuses(now_secs()),
        &[authoritative("k1", true, None)],
    );
    assert_eq!(
        ops,
        vec![ReconcileOp::SetEnabled(KeyId::new("k1"), true)],
        "case=resurrect"
    );
}

#[test]
fn steady_state_yields_no_operations() {
    let pool = KeyPool::new(vec![KeyId::new("k1"), KeyId::new("k2")]);
    let authoritative = [
        authoritative("k1", true, None),
        authoritative("k2", true, None),
    ];
    let ops = reconcile_ops(&pool.statuses(now_secs()), &authoritative);
    assert!(ops.is_empty(), "case=noop ops={ops:?}");
}

#[test]
fn cooldown_keys_are_never_touched_by_enablement() {
    let mut pool = KeyPool::new(vec![KeyId::new("k1"), KeyId::new("k2")]);
    let session = SessionId::new("s");
    let first = pool.select(&session, now_secs()).expect("select");
    pool.failover(
        &session,
        first.key_id(),
        FailureKind::RateLimited,
        now_secs(),
    )
    .expect("failover target");
    let cooling = first.key_id().clone();
    let authoritative = [
        authoritative(cooling.as_str(), true, None),
        authoritative(
            if cooling.as_str() == "k1" { "k2" } else { "k1" },
            true,
            None,
        ),
    ];
    let ops = reconcile_ops(&pool.statuses(now_secs()), &authoritative);
    assert!(ops.is_empty(), "case=cooldown-untouched ops={ops:?}");
}

#[test]
fn clear_signal_targets_invalid_credential_latch() {
    let mut pool = KeyPool::new(vec![KeyId::new("k1"), KeyId::new("k2")]);
    let session = SessionId::new("s");
    let first = pool.select(&session, now_secs()).expect("select");
    pool.failover(
        &session,
        first.key_id(),
        FailureKind::InvalidCredential,
        now_secs(),
    )
    .expect("failover");
    let key =
        authoritative(first.key_id().as_str(), true, None).with_clear_invalid_credential(true);
    let survivor = authoritative(
        if first.key_id().as_str() == "k1" {
            "k2"
        } else {
            "k1"
        },
        true,
        None,
    );
    let ops = reconcile_ops(&pool.statuses(now_secs()), &[key, survivor]);
    assert_eq!(
        ops,
        vec![ReconcileOp::ClearInvalidCredential(first.key_id().clone())],
        "case=clear-op"
    );
}

// ---- apply_pool_sync through the forwarder ----

#[tokio::test]
async fn apply_pool_sync_adds_removes_and_latches() {
    let storage = seed_storage(Some(1_000_000)).await;
    let pool = KeyPool::new(vec![KeyId::new("key-a"), KeyId::new("key-b")]);
    let service = forwarder(FakeUpstream::new(vec![]), storage, pool);
    let authoritative = [
        authoritative("key-a", true, None),
        authoritative(
            "boot-key-3",
            true,
            Some(DisableCauseWire::InvalidCredential),
        ),
    ];
    service.apply_pool_sync(&authoritative, now_secs());
    let statuses = service.pool_statuses(now_secs());
    let ids: Vec<&str> = statuses.iter().map(|s| s.key_id().as_str()).collect();
    assert_eq!(ids, vec!["key-a", "boot-key-3"], "case=set-converged");
    let latched = statuses
        .iter()
        .find(|s| s.key_id().as_str() == "boot-key-3")
        .expect("latched key");
    assert_eq!(
        latched.lifecycle(),
        KeyLifecycle::Disabled,
        "case=cause-disabled"
    );
}

#[tokio::test]
async fn removed_key_fails_sticky_sessions_over() {
    // docs/specs/core/06-account-service.md pool-sync rule 3: a sticky
    // mapping whose key is removed fails over exactly as if the key had
    // reported an upstream failure.
    let storage = seed_storage(Some(1_000_000)).await;
    let pool = KeyPool::new(vec![KeyId::new("key-a"), KeyId::new("key-b")]);
    let upstream = FakeUpstream::new(vec![
        Script::Respond {
            status: 200,
            content_type: Some("application/json"),
            chunks: vec![b"{}".to_vec()],
            terminal_error: None,
        },
        Script::Respond {
            status: 200,
            content_type: Some("application/json"),
            chunks: vec![b"{}".to_vec()],
            terminal_error: None,
        },
    ]);
    let service = forwarder(upstream, storage, pool);

    // Pin one session through a first request.
    let first = service
        .open(make_request("sticky-sync"))
        .await
        .expect("first request");
    drop(first);

    // Remove every key but key-b; the next request of the same session must
    // still be served, never fail as pool-exhausted.
    let authoritative = [authoritative("key-b", true, None)];
    service.apply_pool_sync(&authoritative, now_secs());
    let second = service.open(make_request("sticky-sync")).await;
    assert!(
        second.is_ok(),
        "case=session-survives err={:?}",
        second.err()
    );
}

#[tokio::test]
async fn clear_invalid_credential_signal_recovers_runtime_report() {
    let storage = seed_storage(Some(1_000_000)).await;
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 401,
        content_type: Some("application/json"),
        chunks: vec![br#"{"error":"bad key"}"#.to_vec()],
        terminal_error: None,
    }]);
    let service = forwarder(upstream, storage, KeyPool::new(vec![KeyId::new("key-a")]));
    let outcome = service
        .open(make_request("recoverable"))
        .await
        .expect("terminal invalid-credential response");
    assert_eq!(
        outcome.head().status(),
        401,
        "case=invalid-credential-status-mirrored"
    );
    drop(outcome);
    let before = service.pool_statuses(now_secs());
    assert_eq!(
        before[0].disabled_reason(),
        Some(DisableReason::InvalidCredential),
        "case=runtime-latched"
    );
    assert_eq!(
        service.pool_sync_report(now_secs()).keys()[0].last_failure(),
        Some(FailureClassWire::InvalidCredential),
        "case=failure-reported-before-recovery"
    );

    let clear = authoritative("key-a", true, None).with_clear_invalid_credential(true);
    service.apply_pool_sync(&[clear], now_secs());
    let after = service.pool_statuses(now_secs());
    assert_eq!(
        after[0].lifecycle(),
        KeyLifecycle::Active,
        "case=runtime-recovered"
    );
    assert_eq!(
        service.pool_sync_report(now_secs()).keys()[0].last_failure(),
        None,
        "case=stale-failure-no-longer-reported"
    );
}

#[tokio::test]
async fn manual_disable_overrides_local_invalid_credential_latch() {
    let storage = seed_storage(Some(1_000_000)).await;
    let mut pool = KeyPool::new(vec![KeyId::new("key-a"), KeyId::new("key-b")]);
    let session = SessionId::new("s");
    let first = pool.select(&session, now_secs()).expect("select");
    pool.failover(
        &session,
        first.key_id(),
        FailureKind::InvalidCredential,
        now_secs(),
    )
    .expect("failover");
    let latched = first.key_id().clone();
    let other = if latched.as_str() == "key-a" {
        "key-b"
    } else {
        "key-a"
    };
    let service = forwarder(FakeUpstream::new(vec![]), storage, pool);
    let authoritative = [
        authoritative(latched.as_str(), false, Some(DisableCauseWire::Manual)),
        authoritative(other, true, None),
    ];
    service.apply_pool_sync(&authoritative, now_secs());
    let statuses = service.pool_statuses(now_secs());
    let status = statuses
        .iter()
        .find(|s| s.key_id() == &latched)
        .expect("latched key");
    assert_eq!(
        status.lifecycle(),
        KeyLifecycle::Disabled,
        "case=stays-disabled"
    );
    assert_eq!(
        status.disabled_reason(),
        Some(DisableReason::Manual),
        "case=manual-replaces-local-invalid"
    );
}

// ---- runtime report conversion ----

#[tokio::test]
async fn runtime_report_carries_status_and_latch() {
    let mut pool = KeyPool::new(vec![KeyId::new("k1"), KeyId::new("k2")]);
    let session = SessionId::new("s");
    let first = pool.select(&session, now_secs()).expect("select");
    pool.failover(
        &session,
        first.key_id(),
        FailureKind::InvalidCredential,
        now_secs(),
    )
    .expect("failover");
    let report = runtime_report(&pool.statuses(now_secs()));
    assert_eq!(report.keys().len(), 2, "case=two keys");
    let latched = report
        .keys()
        .iter()
        .find(|k| k.key_id() == first.key_id().as_str())
        .expect("latched report");
    assert_eq!(
        latched.last_failure(),
        Some(FailureClassWire::InvalidCredential),
        "case=invalid-credential reported"
    );
    assert_eq!(
        latched.invalid_credential_observed_at_unix(),
        Some(now_secs()),
        "case=observation-epoch-reported"
    );
}

#[tokio::test]
async fn runtime_report_carries_meter_snapshots() {
    let storage = seed_storage(Some(1_000_000)).await;
    let pool = KeyPool::new(vec![KeyId::new("key-a")]);
    let service = forwarder(FakeUpstream::new(vec![]), storage, pool);
    let meters = ocp_kernel_keypool::UpstreamMeters::new(
        None,
        None,
        Some(ocp_kernel_keypool::MeterSnapshot::new(
            ocp_kernel_keypool::MeterStatus::RateLimited,
            100,
            now_secs() + 86_400,
            now_secs(),
        )),
    );
    service.update_pool_meters(&KeyId::new("key-a"), meters);
    let report = service.pool_sync_report(now_secs());
    let monthly = report.keys()[0]
        .meters()
        .monthly()
        .expect("monthly meter rides the report");
    assert_eq!(
        monthly.status(),
        MeterStatusWire::RateLimited,
        "case=meter-status"
    );
    assert_eq!(monthly.percent(), 100, "case=meter-percent");
}

// ---- proxy-owned meter polling (spec rule 6) ----

#[tokio::test]
async fn meter_poll_pushes_upstream_meters_into_the_pool() {
    let storage = seed_storage(Some(1_000_000)).await;
    let upstream = FakeUpstream::new(vec![]);
    upstream.set_usage_meter(true, 100, now_secs() + 86_400);
    let pool = KeyPool::new(vec![KeyId::new("key-a"), KeyId::new("key-b")]);
    let service = forwarder(upstream, storage, pool);

    let updated = service.poll_upstream_meters().await;
    assert!(updated >= 1, "case=polled updated={updated}");

    // A fresh rate-limited monthly meter excludes the key from selection:
    // with both keys limited the pool is exhausted, proving meters landed.
    let statuses = service.pool_statuses(now_secs());
    let limited = statuses
        .iter()
        .filter(|s| {
            s.meters()
                .monthly()
                .is_some_and(|m| m.status() == ocp_kernel_keypool::MeterStatus::RateLimited)
        })
        .count();
    assert!(limited >= 1, "case=meters-in-pool limited={limited}");
}

#[tokio::test]
async fn meter_poll_without_material_is_a_noop() {
    // Keys without material are skipped; the poll never fails the pool.
    let storage = seed_storage(Some(1_000_000)).await;
    let pool = KeyPool::new(vec![KeyId::new("no-such-key")]);
    let service = forwarder(FakeUpstream::new(vec![]), storage, pool);
    let updated = service.poll_upstream_meters().await;
    assert_eq!(updated, 0, "case=no-material-noop");
}

#[tokio::test]
async fn free_models_enabled_false_syncs_and_blocks_free_model_selection() {
    let storage = seed_storage(Some(1_000_000)).await;
    let upstream = FakeUpstream::new(vec![]);
    upstream.set_free_models(Ok(HashSet::from(["free-model".to_owned()])));
    let pool = KeyPool::new(vec![KeyId::new("key-a")]);
    let service = forwarder(upstream, storage, pool);

    service.poll_upstream_meters().await;
    service.apply_pool_sync(
        &[authoritative("key-a", true, None).with_free_models_enabled(false)],
        now_secs(),
    );

    let status = service
        .pool_status(&KeyId::new("key-a"), now_secs())
        .expect("key-a status");
    assert!(!status.free_models_enabled(), "case=synced-false");

    let free_req = ocp_edge_api::InferenceRequest::new(
        ocp_pipeline_core::ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        br#"{"model":"free-model","stream":true,"messages":[]}"#.to_vec(),
        ocp_edge_api::DownstreamCredential::new(fakes::TEST_TOKEN.to_owned()),
        Some("s-free".to_owned()),
    )
    .expect("valid request");
    let err = match service.open(free_req).await {
        Ok(_) => panic!("free model must be blocked when free_models_enabled is false"),
        Err(err) => err,
    };
    assert_eq!(
        err.code(),
        ErrorCode::PoolExhaustedError,
        "case=free-model-blocked"
    );
}

#[test]
fn disable_reason_mapping_covers_manual() {
    let mut pool = KeyPool::new(vec![KeyId::new("k1")]);
    pool.set_enabled(&KeyId::new("k1"), false).expect("disable");
    assert_eq!(
        status_of(&pool, "k1").disabled_reason(),
        Some(DisableReason::Manual),
        "case=manual-disable-visible"
    );
}

fn make_request(session: &str) -> ocp_edge_api::InferenceRequest {
    ocp_edge_api::InferenceRequest::new(
        ocp_pipeline_core::ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        br#"{"model":"gpt-test","stream":true,"messages":[]}"#.to_vec(),
        ocp_edge_api::DownstreamCredential::new(fakes::TEST_TOKEN.to_owned()),
        Some(session.to_owned()),
    )
    .expect("valid request")
}
