//! Tests for pool-sync: authoritative responses and invalid-credential recovery.

use ocp_internal_api::{
    DisableCauseWire, FailureClassWire, MetersWire, PoolSyncRequest, RuntimeKeyStatusWire,
};
use ocp_kernel_keypool::{DisableReason, KeyId};
use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, KeyPoolStore, StoredAlias,
    StoredUpstreamKey, UpstreamKeySecret,
};
use ocp_storage_inmem::InMemoryStorage;

use ocp_console_usecases::PoolRuntime;

use crate::registry_pool::RegistryPoolInspector;

use super::{RuntimeRegistry, sync};

pub(super) const NOW: u64 = 300;

pub(super) async fn seed_key(storage: &InMemoryStorage, id: &str, secret: &str, enabled: bool) {
    let record = StoredUpstreamKey::new(
        KeyId::new(id),
        UpstreamKeySecret::new(secret.to_owned()),
        enabled,
        1,
    );
    storage.upsert_upstream_key(&record).await.unwrap();
}

pub(super) async fn seed_alias(storage: &InMemoryStorage, alias: StoredAlias) {
    let audit = AliasAuditEntry::new(
        format!("seed-{}", alias.id()),
        alias.id(),
        "seed",
        vec![],
        alias.targets().to_vec(),
        alias.updated_at_unix(),
    )
    .unwrap();
    storage
        .apply_alias_change(AliasChange::Create(alias), audit)
        .await
        .unwrap();
}

async fn delete_stored_alias(storage: &InMemoryStorage, id: &str) {
    let alias = storage.find_alias(id).await.unwrap().expect("stored");
    let audit = AliasAuditEntry::new(
        format!("del-{id}"),
        id,
        "seed",
        alias.targets().to_vec(),
        vec![],
        alias.updated_at_unix() + 1,
    )
    .unwrap();
    storage
        .apply_alias_change(
            AliasChange::Delete {
                id: id.to_owned(),
                expected_updated_at_unix: alias.updated_at_unix(),
            },
            audit,
        )
        .await
        .unwrap();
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
async fn stale_report_after_operator_reenable_signals_clear_and_key_recovers() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let stale_request = PoolSyncRequest::new(vec![report_invalid_at(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
        100,
    )]);
    sync(&storage, &registry, &stale_request, NOW)
        .await
        .unwrap();

    // Explicit operator re-enable at t=200. The stale proxy report at t=100 is
    // still in flight and must not latch again.
    storage
        .set_upstream_key_enabled(&KeyId::new("uk-a"), true, 200)
        .await
        .unwrap();
    let response = sync(&storage, &registry, &stale_request, NOW)
        .await
        .unwrap();
    let key = &response.keys()[0];
    assert!(key.enabled(), "case=stale-report-not-relatched");
    assert_eq!(key.disable_cause(), None, "case=enabled-cause-clear");
    assert!(key.clear_invalid_credential(), "case=clear-signal-present");

    // Repeating the same stale round (as after a lost response) repeats the
    // clear signal instead of flapping back to disabled.
    let response = sync(&storage, &registry, &stale_request, NOW)
        .await
        .unwrap();
    assert!(
        response.keys()[0].enabled() && response.keys()[0].clear_invalid_credential(),
        "case=clear-repeated-until-proxy-recovers"
    );

    // Once the proxy applied the signal it stops reporting invalid credential;
    // the account retires the recovery signal and the key serves normally.
    let recovered_report = PoolSyncRequest::new(vec![report_for("uk-a", None)]);
    let response = sync(&storage, &registry, &recovered_report, NOW)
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

#[tokio::test]
async fn disable_cause_and_latch_survive_restart() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let first_run = RuntimeRegistry::new();
    let invalid = PoolSyncRequest::new(vec![report_for(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
    )]);
    let response = sync(&storage, &first_run, &invalid, NOW).await.unwrap();
    assert_eq!(
        response.keys()[0].disable_cause(),
        Some(DisableCauseWire::InvalidCredential),
        "case=first-run-latch"
    );
    let stored = storage.list_upstream_keys().await.unwrap();
    assert_eq!(
        stored[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=cause-persisted"
    );

    // New registry over the same storage models a console-service restart.
    let restarted = RuntimeRegistry::new();
    let response = sync(&storage, &restarted, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    let key = &response.keys()[0];
    assert!(!key.enabled(), "case=stays-disabled-across-restart");
    assert_eq!(
        key.disable_cause(),
        Some(DisableCauseWire::InvalidCredential),
        "case=cause-survives-restart"
    );
    let statuses = RegistryPoolInspector::new(restarted.clone()).statuses(NOW + 100);
    assert_eq!(
        statuses[0].disabled_reason(),
        Some(DisableReason::InvalidCredential),
        "case=status-cause-survives-restart"
    );

    // Another restart round still reports the persisted cause.
    let restarted_again = RuntimeRegistry::new();
    let response = sync(&storage, &restarted_again, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert_eq!(
        response.keys()[0].disable_cause(),
        Some(DisableCauseWire::InvalidCredential),
        "case=cause-still-reported"
    );
}

#[tokio::test]
async fn operator_manual_disable_overrides_invalid_credential_cause() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let invalid = PoolSyncRequest::new(vec![report_for(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
    )]);
    sync(&storage, &registry, &invalid, NOW).await.unwrap();
    storage
        .set_upstream_key_enabled(&KeyId::new("uk-a"), false, 350)
        .await
        .unwrap();
    let response = sync(&storage, &registry, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert_eq!(
        response.keys()[0].disable_cause(),
        Some(DisableCauseWire::Manual),
        "case=manual-overrides-invalid"
    );
    let stored = storage.list_upstream_keys().await.unwrap();
    assert_eq!(
        stored[0].disable_cause(),
        Some(DisableReason::Manual),
        "case=manual-cause-persisted"
    );
}

#[tokio::test]
async fn continuing_invalid_report_never_restores_invalid_cause_over_manual_disable() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();
    let invalid = PoolSyncRequest::new(vec![report_invalid_at(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
        100,
    )]);
    sync(&storage, &registry, &invalid, NOW).await.unwrap();
    storage
        .set_upstream_key_enabled(&KeyId::new("uk-a"), false, 350)
        .await
        .unwrap();

    // A genuine proxy report newer than last_enabled still arrives while the
    // key is manually disabled: the manual cause stays authoritative.
    let continuing = PoolSyncRequest::new(vec![report_invalid_at(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
        400,
    )]);
    let response = sync(&storage, &registry, &continuing, NOW).await.unwrap();
    let key = &response.keys()[0];
    assert!(!key.enabled(), "case=remains-disabled");
    assert_eq!(
        key.disable_cause(),
        Some(DisableCauseWire::Manual),
        "case=manual-cause-preserved"
    );
    let stored = storage.list_upstream_keys().await.unwrap();
    assert_eq!(
        stored[0].disable_cause(),
        Some(DisableReason::Manual),
        "case=stored-manual-cause"
    );
    assert_eq!(
        stored[0].last_enabled_at_unix(),
        1,
        "case=last-enabled-kept"
    );
    let statuses = RegistryPoolInspector::new(registry).statuses(NOW + 100);
    assert_eq!(
        statuses[0].disabled_reason(),
        Some(DisableReason::Manual),
        "case=inspector-manual-cause"
    );
}

#[tokio::test]
async fn stale_report_after_restart_and_operator_reenable_signals_clear() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    let first_run = RuntimeRegistry::new();
    let stale_request = PoolSyncRequest::new(vec![report_invalid_at(
        "uk-a",
        Some(FailureClassWire::InvalidCredential),
        100,
    )]);
    sync(&storage, &first_run, &stale_request, NOW)
        .await
        .unwrap();
    storage
        .set_upstream_key_enabled(&KeyId::new("uk-a"), true, 200)
        .await
        .unwrap();

    // The account restarted after the operator re-enable: the new registry has
    // no latch memory, but an enabled key reporting invalid credential still
    // triggers the clear signal until the proxy recovers.
    let restarted = RuntimeRegistry::new();
    let response = sync(&storage, &restarted, &stale_request, NOW)
        .await
        .unwrap();
    let key = &response.keys()[0];
    assert!(key.enabled(), "case=stored-enabled");
    assert!(key.clear_invalid_credential(), "case=clear-signalled");
    let recovered = PoolSyncRequest::new(vec![report_for("uk-a", None)]);
    let response = sync(&storage, &restarted, &recovered, NOW).await.unwrap();
    assert!(
        !response.keys()[0].clear_invalid_credential(),
        "case=clear-retired"
    );
}

#[tokio::test]
async fn manual_disable_of_unlatched_key_reports_manual_cause_after_restart() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", false).await;
    let restarted = RuntimeRegistry::new();
    let response = sync(&storage, &restarted, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert_eq!(
        response.keys()[0].disable_cause(),
        Some(DisableCauseWire::Manual),
        "case=manual-cause"
    );
    let statuses = RegistryPoolInspector::new(restarted).statuses(NOW);
    assert_eq!(
        statuses[0].disabled_reason(),
        Some(DisableReason::Manual),
        "case=manual-status"
    );
}

#[tokio::test]
async fn sync_propagates_trace_enabled_on_authoritative_keys() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-a", "oc_sk_alpha0000000000000", true).await;
    seed_key(&storage, "uk-b", "oc_sk_bravo0000000000000", true).await;
    storage
        .set_upstream_key_trace_enabled(&KeyId::new("uk-b"), true)
        .await
        .unwrap();
    let registry = RuntimeRegistry::new();
    let response = sync(&storage, &registry, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert!(!response.keys()[0].trace_enabled(), "case=uk-a-false");
    assert!(response.keys()[1].trace_enabled(), "case=uk-b-true");
}

// --- pool-key ops ingestion through the sync round ---

pub(super) fn ops_request(boot: &str, key_id: &str, served: u64) -> PoolSyncRequest {
    use ocp_internal_api::{KeyOpsWire, OpsReportWire, ServedCountWire, ServedStatusWire};
    let ops = OpsReportWire::new(
        boot.to_owned(),
        vec![100, 250, 500, 1000, 2500, 5000, 10000, 30000, 60000],
        vec![KeyOpsWire::new(
            key_id.to_owned(),
            vec![ServedCountWire::new(
                "muse-large".to_owned(),
                ServedStatusWire::Completed,
                served,
            )],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
        )],
    );
    PoolSyncRequest::new(vec![report_for(key_id, None)]).with_ops(Some(ops))
}

pub(super) async fn ops_metric_sum(storage: &InMemoryStorage, metric: &str) -> f64 {
    use ocp_metrics_engine::{Aggregation, MetricName, RangeQuery, Resolution};
    use ocp_storage_contract::TimeSeriesStore;
    let query = RangeQuery::new(
        MetricName::new(metric).unwrap(),
        Vec::new(),
        0,
        NOW + 86_400,
        Some(Resolution::Minute),
        Vec::new(),
        Aggregation::Sum,
    )
    .unwrap();
    storage
        .query_range(&query)
        .await
        .unwrap()
        .iter()
        .flat_map(|stream| stream.points.iter())
        .map(|point| point.value)
        .sum()
}

#[tokio::test]
async fn sync_round_ingests_ops_counters_without_double_counting() {
    let storage = InMemoryStorage::new();
    seed_key(&storage, "uk-1", "oc_sk_alpha0000000000000", true).await;
    let registry = RuntimeRegistry::new();

    sync(&storage, &registry, &ops_request("boot-a", "uk-1", 10), NOW)
        .await
        .unwrap();
    sync(&storage, &registry, &ops_request("boot-a", "uk-1", 13), NOW)
        .await
        .unwrap();
    // Proxy restart: the delta is the post-restart reported value itself.
    sync(&storage, &registry, &ops_request("boot-b", "uk-1", 2), NOW)
        .await
        .unwrap();

    assert_eq!(
        ops_metric_sum(&storage, "ocp_upstream_requests_total").await,
        15.0,
        "case=cumulative-10+3+2"
    );
    // Repeating the final round redelivers an identical payload: idempotent.
    sync(&storage, &registry, &ops_request("boot-b", "uk-1", 2), NOW)
        .await
        .unwrap();
    assert_eq!(
        ops_metric_sum(&storage, "ocp_upstream_requests_total").await,
        15.0,
        "case=redelivery-no-double-count"
    );
    // Sticky gauges ride the same round.
    assert_eq!(
        ops_metric_sum(&storage, "ocp_failover_events_total").await,
        0.0,
        "case=no-failovers-reported"
    );
}

#[tokio::test]
async fn meter_refresh_requests_ride_one_sync_response_then_drain() {
    let registry = RuntimeRegistry::new();
    registry.request_meter_refresh("uk-1");
    registry.request_meter_refresh("uk-1");
    registry.request_meter_refresh("uk-2");

    // The drain is what the sync response carries: deduplicated key ids,
    // consumed exactly once.
    let mut first = registry.take_meter_refresh();
    first.sort();
    assert_eq!(
        first,
        vec!["uk-1".to_owned(), "uk-2".to_owned()],
        "case=dedup"
    );
    assert!(
        registry.take_meter_refresh().is_empty(),
        "case=drained-at-most-once"
    );
}

#[tokio::test]
async fn response_carries_authoritative_aliases_and_skips_drafts() {
    let storage = InMemoryStorage::new();
    let alias = StoredAlias::new(
        "fast",
        vec![
            AliasTarget::new("opencode-go", "kimi-k3", 70).unwrap(),
            AliasTarget::new("deepseek", "deepseek-flash", 30).unwrap(),
        ],
        1,
        2,
    )
    .unwrap();
    seed_alias(&storage, alias.clone()).await;
    let draft = StoredAlias::new("draft", vec![], 1, 1).unwrap();
    seed_alias(&storage, draft.clone()).await;
    let registry = RuntimeRegistry::new();

    let response = sync(&storage, &registry, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert_eq!(
        response.aliases().expect("aliases carried").len(),
        1,
        "case=draft-not-synced"
    );
    let wire = &response.aliases().expect("aliases carried")[0];
    assert_eq!(wire.id(), "fast");
    assert_eq!(wire.targets().len(), 2);
    assert_eq!(
        wire.targets()
            .iter()
            .find(|target| target.provider() == "opencode-go")
            .expect("opencode target")
            .weight(),
        70
    );

    // A removal round carries the empty authoritative set: the proxy replaces
    // its whole table, so the alias stops being served.
    delete_stored_alias(&storage, "fast").await;
    let response = sync(&storage, &registry, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    assert!(
        response.aliases().expect("aliases carried").is_empty(),
        "case=removed-from-next-round"
    );
}

#[tokio::test]
async fn response_skips_disabled_aliases() {
    let storage = InMemoryStorage::new();
    let enabled = StoredAlias::new(
        "fast",
        vec![AliasTarget::new("opencode-go", "kimi-k3", 70).unwrap()],
        1,
        2,
    )
    .unwrap();
    seed_alias(&storage, enabled).await;
    let disabled = StoredAlias::new(
        "slow",
        vec![AliasTarget::new("deepseek", "deepseek-flash", 30).unwrap()],
        1,
        2,
    )
    .unwrap()
    .with_enabled(false, 2)
    .unwrap();
    seed_alias(&storage, disabled).await;
    let registry = RuntimeRegistry::new();

    let response = sync(&storage, &registry, &PoolSyncRequest::default(), NOW)
        .await
        .unwrap();
    let aliases = response.aliases().expect("aliases carried");
    assert_eq!(aliases.len(), 1, "case=disabled-not-synced");
    assert_eq!(aliases[0].id(), "fast", "case=enabled-only");
}
