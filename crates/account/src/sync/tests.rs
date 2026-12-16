//! Tests for pool-sync: authoritative responses and invalid-credential recovery.

use ocp_internal_api::{
    DisableCauseWire, FailureClassWire, MetersWire, PoolSyncRequest, RuntimeKeyStatusWire,
};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;

use super::{RuntimeRegistry, sync};

const NOW: u64 = 300;

async fn seed_key(storage: &InMemoryStorage, id: &str, secret: &str, enabled: bool) {
    let record = StoredUpstreamKey::new(
        KeyId::new(id),
        UpstreamKeySecret::new(secret.to_owned()),
        enabled,
        1,
    );
    storage.upsert_upstream_key(&record).await.unwrap();
}

fn report_for(key_id: &str, failure: Option<FailureClassWire>) -> RuntimeKeyStatusWire {
    report_invalid_at(key_id, failure, 100)
}

fn report_invalid_at(
    key_id: &str,
    failure: Option<FailureClassWire>,
    observed_at: u64,
) -> RuntimeKeyStatusWire {
    RuntimeKeyStatusWire::new(key_id.to_owned(), 0, MetersWire::default())
        .with_last_failure(failure)
        .with_invalid_credential_observed_at(
            (failure == Some(FailureClassWire::InvalidCredential)).then_some(observed_at),
        )
}

#[tokio::test]
async fn response_carries_full_authoritative_set_with_material() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    seed_key(&storage, "uk-b", "oc_sk_bravo0000000000000", false).await;
    let registry = RuntimeRegistry::new();
    let response = sync(&storage, &registry, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert_eq!(response.keys().len(), 2, "case=full-set");
    let alpha = &response.keys()[0];
    assert_eq!(alpha.key_id(), "uk-a", "case=ordered");
    assert_eq!(
        alpha.material().expose(),
        "oc_sk_alpha0000000000000",
        "case=material"
    );
    assert!(alpha.enabled(), "case=enabled");
    assert_eq!(alpha.disable_cause(), None, "case=no-cause-when-enabled");
    let bravo = &response.keys()[1];
    assert!(!bravo.enabled(), "case=disabled");
    assert_eq!(
        bravo.disable_cause(),
        Some(DisableCauseWire::Manual),
        "case=manual-default"
    );
}

#[tokio::test]
async fn invalid_credential_report_latches_disable() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let request = PoolSyncRequest::new(vec![report_for(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
    )]);
    let response = sync(&storage, &registry, &request, NOW).await.unwrap();
    let key = &response.keys()[0];
    assert!(!key.enabled(), "case=latched-disabled");
    assert_eq!(
        key.disable_cause(),
        Some(DisableCauseWire::InvalidCredential),
        "case=latched-cause"
    );
    // Sync never resurrects the key by itself: repeated rounds keep it disabled.
    let response = sync(&storage, &registry, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert!(!response.keys()[0].enabled(), "case=never-resurrected");
}

#[tokio::test]
async fn stale_report_after_admin_reenable_signals_clear_and_key_recovers() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let stale_request = PoolSyncRequest::new(vec![report_invalid_at(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
        100,
    )]);
    sync(&storage, &registry, &stale_request, 150)
        .await
        .unwrap();

    // Explicit admin re-enable at t=200. The stale proxy report at t=100 is
    // still in flight and must not latch again.
    storage
        .set_upstream_key_enabled(&KeyId::new("uk-a"), true, 200)
        .await
        .unwrap();
    let response = sync(&storage, &registry, &stale_request, 210)
        .await
        .unwrap();
    let key = &response.keys()[0];
    assert!(key.enabled(), "case=stale-report-not-relatched");
    assert_eq!(key.disable_cause(), None, "case=enabled-cause-clear");
    assert!(key.clear_invalid_credential(), "case=clear-signal-present");

    // Repeating the same stale round (as after a lost response) repeats the
    // clear signal instead of flapping back to disabled.
    let response = sync(&storage, &registry, &stale_request, 220)
        .await
        .unwrap();
    assert!(
        response.keys()[0].enabled() && response.keys()[0].clear_invalid_credential(),
        "case=clear-repeated-until-proxy-recovers"
    );

    // Once the proxy applied the signal it stops reporting invalid credential;
    // the account retires the recovery signal and the key serves normally.
    let recovered_report = PoolSyncRequest::new(vec![report_for("uk-a", None)]);
    let response = sync(&storage, &registry, &recovered_report, 230)
        .await
        .unwrap();
    let key = &response.keys()[0];
    assert!(key.enabled(), "case=key-serves-again");
    assert!(!key.clear_invalid_credential(), "case=clear-signal-retired");
}

#[tokio::test]
async fn new_invalid_credential_after_reenable_latches_again() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    storage
        .set_upstream_key_enabled(&KeyId::new("uk-a"), true, 200)
        .await
        .unwrap();
    let request = PoolSyncRequest::new(vec![report_invalid_at(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
        201,
    )]);
    let response = sync(&storage, &registry, &request, NOW).await.unwrap();
    assert!(!response.keys()[0].enabled(), "case=new-failure-latches");
    assert_eq!(
        response.keys()[0].disable_cause(),
        Some(DisableCauseWire::InvalidCredential),
        "case=new-failure-cause"
    );
}

#[tokio::test]
async fn runtime_reports_are_recorded_as_last_known() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let report = report_for("uk-a", Some(FailureClassWire::RateLimited))
        .with_cooldown_until(Some(1_700_000_300));
    let request = PoolSyncRequest::new(vec![report]);
    sync(&storage, &registry, &request, NOW).await.unwrap();
    let status = registry.status("uk-a").unwrap();
    assert_eq!(
        status.cooldown_until_unix(),
        Some(1_700_000_300),
        "case=cooldown-recorded"
    );
    // A rate-limit report never disables the key: cooldown is purely proxy
    // runtime state.
    let stored = storage.list_upstream_keys().await.unwrap();
    assert!(stored[0].enabled(), "case=rate-limit-not-latched");
}

#[tokio::test]
async fn reports_for_unknown_keys_never_latch() {
    let storage = InMemoryStorage::new();
    let registry = RuntimeRegistry::new();
    let request = PoolSyncRequest::new(vec![report_for(
        "uk-ghost",
        Some(FailureClassWire::InvalidCredential),
    )]);
    let response = sync(&storage, &registry, &request, NOW).await.unwrap();
    assert!(response.keys().is_empty(), "case=empty-set");
}
