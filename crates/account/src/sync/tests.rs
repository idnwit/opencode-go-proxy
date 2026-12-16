//! Tests for pool-sync: authoritative responses and the invalid-credential latch.

use ocp_internal_api::{
    DisableCauseWire, FailureClassWire, MetersWire, PoolSyncRequest, RuntimeKeyStatusWire,
};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;

use super::{RuntimeRegistry, sync};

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
    RuntimeKeyStatusWire::new(key_id.to_owned(), 0, MetersWire::default())
        .with_last_failure(failure)
}

#[tokio::test]
async fn response_carries_full_authoritative_set_with_material() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    seed_key(&storage, "uk-b", "oc_sk_bravo0000000000000", false).await;
    let registry = RuntimeRegistry::new();
    let response = sync(&storage, &registry, &PoolSyncRequest::default())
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
    let response = sync(&storage, &registry, &request).await.unwrap();
    let key = &response.keys()[0];
    assert!(!key.enabled(), "case=latched-disabled");
    assert_eq!(
        key.disable_cause(),
        Some(DisableCauseWire::InvalidCredential),
        "case=latched-cause"
    );
    // Sync never resurrects the key: repeated rounds keep it disabled.
    let response = sync(&storage, &registry, &PoolSyncRequest::default())
        .await
        .unwrap();
    assert!(!response.keys()[0].enabled(), "case=never-resurrected");
}

#[tokio::test]
async fn explicit_admin_reenable_clears_latch() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let request = PoolSyncRequest::new(vec![report_for(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
    )]);
    sync(&storage, &registry, &request).await.unwrap();
    // The only resurrection path of the spec: an explicit admin re-enable.
    storage
        .set_upstream_key_enabled(&KeyId::new("uk-a"), true)
        .await
        .unwrap();
    let response = sync(&storage, &registry, &PoolSyncRequest::default())
        .await
        .unwrap();
    let key = &response.keys()[0];
    assert!(key.enabled(), "case=re-enabled");
    assert_eq!(key.disable_cause(), None, "case=latch-cleared");
}

#[tokio::test]
async fn runtime_reports_are_recorded_as_last_known() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let report = report_for("uk-a", Some(FailureClassWire::RateLimited))
        .with_cooldown_until(Some(1_700_000_300));
    let request = PoolSyncRequest::new(vec![report]);
    sync(&storage, &registry, &request).await.unwrap();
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
    let response = sync(&storage, &registry, &request).await.unwrap();
    assert!(response.keys().is_empty(), "case=empty-set");
}
