//! Telemetry isolation (`P1`) and provider attribution of pool-sync ops
//! ingestion, over a storage double whose ops writes can be made to fail.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use ocp_internal_api::{
    MeterSnapshotWire, MeterStatusWire, MetersWire, OpsHistogramWire, PoolSyncRequest,
    RuntimeKeyStatusWire,
};
use ocp_kernel_keypool::KeyId;
use ocp_metrics_engine::{Aggregation, IngestPoint, MetricName, RangeQuery, Resolution};
use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, KeyPoolStore, OpsCheckpoint,
    OpsCheckpointStore, StorageError, StoredAlias, StoredUpstreamKey, TimeSeriesStore,
    UpstreamKeySecret,
};
use ocp_storage_inmem::InMemoryStorage;

use super::tests::{NOW, ops_metric_sum, ops_request, seed_alias, seed_key};
use super::{RuntimeRegistry, sync};

#[derive(Default)]
struct FlakyOpsStore {
    inner: InMemoryStorage,
    fail_load: AtomicBool,
    fail_ingest: AtomicBool,
    key_listings: AtomicUsize,
}

impl OpsCheckpointStore for FlakyOpsStore {
    async fn load_ops_checkpoints(&self) -> Result<Vec<OpsCheckpoint>, StorageError> {
        if self.fail_load.load(Ordering::SeqCst) {
            return Err(StorageError::Unavailable);
        }
        self.inner.load_ops_checkpoints().await
    }
    async fn ingest_ops_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
        checkpoints: &[OpsCheckpoint],
    ) -> Result<bool, StorageError> {
        if self.fail_ingest.load(Ordering::SeqCst) {
            return Err(StorageError::Unavailable);
        }
        self.inner
            .ingest_ops_batch(batch_id, now_unix_s, points, checkpoints)
            .await
    }
}

impl KeyPoolStore for FlakyOpsStore {
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError> {
        self.key_listings.fetch_add(1, Ordering::SeqCst);
        self.inner.list_upstream_keys().await
    }
    async fn upsert_upstream_key(&self, key: &StoredUpstreamKey) -> Result<(), StorageError> {
        self.inner.upsert_upstream_key(key).await
    }
    async fn upsert_upstream_keys(&self, keys: &[StoredUpstreamKey]) -> Result<(), StorageError> {
        self.inner.upsert_upstream_keys(keys).await
    }
    async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
        now_unix: u64,
    ) -> Result<(), StorageError> {
        self.inner
            .set_upstream_key_enabled(id, enabled, now_unix)
            .await
    }
    async fn set_upstream_key_free_models_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.inner
            .set_upstream_key_free_models_enabled(id, enabled)
            .await
    }
    async fn set_upstream_key_trace_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.inner.set_upstream_key_trace_enabled(id, enabled).await
    }
    async fn latch_invalid_credential(&self, id: &KeyId, at: u64) -> Result<(), StorageError> {
        self.inner.latch_invalid_credential(id, at).await
    }
    async fn delete_upstream_key(&self, id: &KeyId) -> Result<(), StorageError> {
        self.inner.delete_upstream_key(id).await
    }
}

impl AliasStore for FlakyOpsStore {
    async fn list_aliases(&self) -> Result<Vec<StoredAlias>, StorageError> {
        self.inner.list_aliases().await
    }
    async fn find_alias(&self, id: &str) -> Result<Option<StoredAlias>, StorageError> {
        self.inner.find_alias(id).await
    }
    async fn apply_alias_change(
        &self,
        change: AliasChange,
        audit: AliasAuditEntry,
    ) -> Result<(), StorageError> {
        self.inner.apply_alias_change(change, audit).await
    }
    async fn list_alias_audit(&self, id: &str) -> Result<Vec<AliasAuditEntry>, StorageError> {
        self.inner.list_alias_audit(id).await
    }
}

#[tokio::test]
async fn failing_ops_ingestion_never_blocks_authoritative_sync() {
    for case in ["load", "ingest"] {
        let store = FlakyOpsStore::default();
        seed_key(&store.inner, "uk-1", "oc_sk_alpha0000000000000", true).await;
        let registry = RuntimeRegistry::new();
        let round = |served| ops_request("boot-a", "uk-1", served);
        sync(&store, &registry, &round(10), NOW).await.unwrap();

        store.fail_load.store(case == "load", Ordering::SeqCst);
        store.fail_ingest.store(case == "ingest", Ordering::SeqCst);
        store
            .set_upstream_key_enabled(&KeyId::new("uk-1"), false, NOW)
            .await
            .unwrap();
        let target = AliasTarget::new("opencode-go", "muse-large", 1).unwrap();
        let alias = StoredAlias::new("fast", vec![target], NOW, NOW).unwrap();
        seed_alias(&store.inner, alias).await;
        let response = sync(&store, &registry, &round(13), NOW)
            .await
            .unwrap_or_else(|_| panic!("case={case} telemetry failure aborted sync"));
        assert!(!response.keys()[0].enabled(), "case={case} disable");
        assert_eq!(
            response.aliases().map(<[_]>::len),
            Some(1),
            "case={case} alias"
        );
        assert_eq!(
            ops_metric_sum(&store.inner, "ocp_upstream_requests_total").await,
            10.0,
            "case={case} nothing-ingested-while-failing"
        );

        // Counters are cumulative and the checkpoint did not advance, so the
        // identical payload redelivered after recovery carries the lost delta.
        store.fail_load.store(false, Ordering::SeqCst);
        store.fail_ingest.store(false, Ordering::SeqCst);
        sync(&store, &registry, &round(13), NOW).await.unwrap();
        assert_eq!(
            ops_metric_sum(&store.inner, "ocp_upstream_requests_total").await,
            13.0,
            "case={case} caught-up"
        );
    }
}

/// One round touching every provider-labelled ops metric of one key.
fn full_ops_request(key_id: &str) -> PoolSyncRequest {
    use ocp_internal_api::{
        ErrorClassWire, ErrorCountWire, FailoverCountWire, FailoverReasonWire, KeyOpsWire,
        ModelCountWire, OpsReportWire, ServedCountWire, ServedStatusWire,
    };
    let model = || "muse-large".to_owned();
    let histogram = || vec![OpsHistogramWire::new(model(), vec![1; 10])];
    let ops = KeyOpsWire::new(
        key_id.to_owned(),
        vec![ServedCountWire::new(
            model(),
            ServedStatusWire::Completed,
            1,
        )],
        vec![ErrorCountWire::new(ErrorClassWire::Upstream5xx, 1)],
        vec![ModelCountWire::new(model(), 1)],
        vec![FailoverCountWire::new(FailoverReasonWire::Upstream5xx, 1)],
        histogram(),
        histogram(),
    );
    let meter = MeterSnapshotWire::new(MeterStatusWire::Ok, 40, 0, 0).unwrap();
    PoolSyncRequest::new(vec![RuntimeKeyStatusWire::new(
        key_id.to_owned(),
        0,
        MetersWire::new(Some(meter), None, None),
    )])
    .with_ops(Some(OpsReportWire::new(
        "boot-a".to_owned(),
        vec![100, 250, 500, 1000, 2500, 5000, 10000, 30000, 60000],
        vec![ops],
    )))
}

async fn provider_labels(storage: &InMemoryStorage, metric: &str) -> BTreeSet<String> {
    let query = RangeQuery::new(
        MetricName::new(metric).unwrap(),
        Vec::new(),
        0,
        NOW + 86_400,
        Some(Resolution::Minute),
        vec!["provider".to_owned()],
        Aggregation::Sum,
    )
    .unwrap();
    let streams = storage.query_range(&query).await.unwrap();
    streams
        .iter()
        .map(|stream| stream.labels.get("provider").unwrap_or("<none>").to_owned())
        .collect()
}

#[tokio::test]
async fn ops_metrics_carry_the_stored_key_provider() {
    for (seeded, want) in [(Some("deepseek"), "deepseek"), (None, "unknown")] {
        let store = FlakyOpsStore::default();
        if let Some(provider) = seeded {
            let secret = UpstreamKeySecret::new("oc_sk_alpha0000000000000".to_owned());
            let key = StoredUpstreamKey::new(KeyId::new("uk-1"), secret, true, 1)
                .with_provider(provider.to_owned());
            store.upsert_upstream_key(&key).await.unwrap();
        }
        let registry = RuntimeRegistry::new();
        sync(&store, &registry, &full_ops_request("uk-1"), NOW)
            .await
            .unwrap();
        for metric in [
            "ocp_upstream_requests_total",
            "ocp_upstream_errors_total",
            "ocp_upstream_5xx_errors_total",
            "ocp_failover_events_total",
            "ocp_ttft_ms",
            "ocp_generation_ms",
            "ocp_upstream_quota_remaining",
        ] {
            assert_eq!(
                provider_labels(&store.inner, metric).await,
                BTreeSet::from([want.to_owned()]),
                "case={want} metric={metric}"
            );
        }
        assert_eq!(
            store.key_listings.load(Ordering::SeqCst),
            1,
            "case={want} one key listing per round"
        );
    }
}
