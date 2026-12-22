//! Tests for ops ingestion: delta computation across steady state, proxy
//! restarts, console restarts, and counter regression, plus gauge emission.

use ocp_internal_api::{
    ErrorClassWire, ErrorCountWire, FailoverCountWire, FailoverReasonWire, KeyOpsWire,
    MeterSnapshotWire, MeterStatusWire, MetersWire, ModelCountWire, OpsHistogramWire,
    OpsReportWire, PoolSyncRequest, RuntimeKeyStatusWire, ServedCountWire, ServedStatusWire,
};
use ocp_metrics_engine::{Aggregation, LabelMatcher, MetricName, RangeQuery, Resolution};
use ocp_storage_contract::{OpsCheckpointStore, TimeSeriesStore};
use ocp_storage_inmem::InMemoryStorage;

use super::EXPECTED_BOUNDS_MS;

const NOW: u64 = 1_700_100_000;

/// Ingests with no stored keys: these cases do not assert provider labels.
async fn ingest_ops(
    storage: &InMemoryStorage,
    now_unix_s: u64,
    request: &PoolSyncRequest,
) -> Result<(), crate::error::AccountError> {
    super::ingest_ops(storage, now_unix_s, &[], request).await
}

fn bounds() -> Vec<u64> {
    EXPECTED_BOUNDS_MS.to_vec()
}

fn key_ops(key_id: &str, served_count: u64, error_count: u64, ttft_tail: u64) -> KeyOpsWire {
    let mut ttft = vec![0_u64; EXPECTED_BOUNDS_MS.len() + 1];
    let last = ttft.len() - 1;
    ttft[last] = ttft_tail;
    KeyOpsWire::new(
        key_id.to_owned(),
        vec![ServedCountWire::new(
            "muse-large".to_owned(),
            ServedStatusWire::Completed,
            served_count,
        )],
        vec![
            ErrorCountWire::new(ErrorClassWire::Upstream5xx, error_count),
            ErrorCountWire::new(ErrorClassWire::RateLimited, 0),
        ],
        vec![ModelCountWire::new("muse-large".to_owned(), error_count)],
        vec![FailoverCountWire::new(FailoverReasonWire::RateLimited, 0)],
        vec![OpsHistogramWire::new("muse-large".to_owned(), ttft)],
        vec![],
    )
}

fn request_with_ops(ops: OpsReportWire) -> PoolSyncRequest {
    PoolSyncRequest::new(vec![RuntimeKeyStatusWire::new(
        "uk-1".to_owned(),
        2,
        MetersWire::new(
            Some(MeterSnapshotWire::new(MeterStatusWire::Ok, 40, 0, 0).unwrap()),
            None,
            None,
        ),
    )])
    .with_ops(Some(ops))
}

async fn metric_total(
    storage: &InMemoryStorage,
    metric: &str,
    label_key: &str,
    label_value: &str,
    aggregation: Aggregation,
) -> f64 {
    let query = RangeQuery::new(
        MetricName::new(metric).unwrap(),
        vec![LabelMatcher::Eq(
            label_key.to_owned(),
            label_value.to_owned(),
        )],
        0,
        NOW + 60,
        Some(Resolution::Minute),
        Vec::new(),
        aggregation,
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

async fn metric_sum(
    storage: &InMemoryStorage,
    metric: &str,
    label_key: &str,
    label_value: &str,
) -> f64 {
    metric_total(storage, metric, label_key, label_value, Aggregation::Sum).await
}

/// Observations of a histogram: `Rate` counts them per second of the minute
/// bucket, while `Sum` would add up the observed values.
async fn histogram_count(storage: &InMemoryStorage, metric: &str, model: &str) -> f64 {
    let per_second = metric_total(storage, metric, "model", model, Aggregation::Rate).await;
    (per_second * Resolution::Minute.duration_secs() as f64).round()
}

async fn sync_round(storage: &InMemoryStorage, boot: &str, served: u64, errors: u64, ttft: u64) {
    let ops = OpsReportWire::new(
        boot.to_owned(),
        bounds(),
        vec![key_ops("uk-1", served, errors, ttft)],
    );
    ingest_ops(storage, NOW, &request_with_ops(ops))
        .await
        .unwrap();
}

#[tokio::test]
async fn steady_state_deltas_emit_once() {
    let storage = InMemoryStorage::new();
    sync_round(&storage, "boot-a", 10, 2, 10).await;
    sync_round(&storage, "boot-a", 15, 3, 12).await;
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_requests_total",
            "model",
            "muse-large"
        )
        .await,
        15.0,
        "case=served-cumulative"
    );
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_errors_total",
            "error_class",
            "upstream_5xx"
        )
        .await,
        3.0,
        "case=errors-aggregate-includes-5xx"
    );
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_5xx_errors_total",
            "model",
            "muse-large"
        )
        .await,
        3.0,
        "case=5xx-per-model"
    );
    assert_eq!(
        histogram_count(&storage, "ocp_ttft_ms", "muse-large").await,
        12.0,
        "case=ttft-histogram-count"
    );
}

#[tokio::test]
async fn proxy_restart_delta_is_reported_value() {
    let storage = InMemoryStorage::new();
    sync_round(&storage, "boot-a", 10, 0, 10).await;
    sync_round(&storage, "boot-b", 4, 0, 4).await;
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_requests_total",
            "model",
            "muse-large"
        )
        .await,
        14.0,
        "case=restart-adds-reported-not-negative"
    );
}

#[tokio::test]
async fn console_restart_with_durable_checkpoint_does_not_double_count() {
    let storage = InMemoryStorage::new();
    sync_round(&storage, "boot-a", 10, 0, 10).await;
    // Simulate a console restart: checkpoints reload from durable storage,
    // the in-process emission state is gone but the checkpoint persists.
    let checkpoints = storage.load_ops_checkpoints().await.unwrap();
    assert_eq!(checkpoints.len(), 1, "case=checkpoint-persisted");
    assert_eq!(checkpoints[0].boot_id(), "boot-a", "case=checkpoint-boot");
    sync_round(&storage, "boot-a", 12, 0, 11).await;
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_requests_total",
            "model",
            "muse-large"
        )
        .await,
        12.0,
        "case=no-double-count"
    );
}

#[tokio::test]
async fn redelivered_identical_round_is_idempotent() {
    let storage = InMemoryStorage::new();
    let ops = OpsReportWire::new(
        "boot-a".to_owned(),
        bounds(),
        vec![key_ops("uk-1", 10, 1, 10)],
    );
    let request = request_with_ops(ops);
    ingest_ops(&storage, NOW, &request).await.unwrap();
    ingest_ops(&storage, NOW, &request).await.unwrap();
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_requests_total",
            "model",
            "muse-large"
        )
        .await,
        10.0,
        "case=redelivery-deduped"
    );
}

#[tokio::test]
async fn counter_regression_treats_reported_as_delta() {
    let storage = InMemoryStorage::new();
    sync_round(&storage, "boot-a", 10, 0, 10).await;
    // Same boot, lower reported value: inconsistency — the reported value
    // itself becomes the delta rather than a saturating zero.
    sync_round(&storage, "boot-a", 4, 0, 4).await;
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_requests_total",
            "model",
            "muse-large"
        )
        .await,
        14.0,
        "case=regression-reported-as-delta"
    );
}

#[tokio::test]
async fn absent_ops_payload_is_noop_but_gauges_emit() {
    let storage = InMemoryStorage::new();
    let request = PoolSyncRequest::new(vec![RuntimeKeyStatusWire::new(
        "uk-1".to_owned(),
        3,
        MetersWire::new(
            Some(MeterSnapshotWire::new(MeterStatusWire::Ok, 40, 0, 0).unwrap()),
            None,
            None,
        ),
    )]);
    ingest_ops(&storage, NOW, &request).await.unwrap();
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_requests_total",
            "upstream_key_id",
            "uk-1"
        )
        .await,
        0.0,
        "case=no-counter-points"
    );
    let quota = storage
        .query_range(
            &RangeQuery::new(
                MetricName::new("ocp_upstream_quota_remaining").unwrap(),
                vec![
                    LabelMatcher::Eq("upstream_key_id".to_owned(), "uk-1".to_owned()),
                    LabelMatcher::Eq("window".to_owned(), "rolling".to_owned()),
                ],
                0,
                NOW + 60,
                Some(Resolution::Minute),
                Vec::new(),
                Aggregation::Avg,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let value: f64 = quota
        .iter()
        .flat_map(|stream| stream.points.iter())
        .map(|point| point.value)
        .sum();
    assert!(
        (value - 0.6).abs() < 1e-9,
        "case=quota-remaining-0.6 got={value}"
    );
    let sticky = storage
        .query_range(
            &RangeQuery::new(
                MetricName::new("ocp_sticky_sessions").unwrap(),
                vec![LabelMatcher::Eq(
                    "upstream_key_id".to_owned(),
                    "uk-1".to_owned(),
                )],
                0,
                NOW + 60,
                Some(Resolution::Minute),
                Vec::new(),
                Aggregation::Avg,
            )
            .unwrap(),
        )
        .await
        .unwrap();
    let value: f64 = sticky
        .iter()
        .flat_map(|stream| stream.points.iter())
        .map(|point| point.value)
        .sum();
    assert!((value - 3.0).abs() < 1e-9, "case=sticky-3 got={value}");
}

#[tokio::test]
async fn mismatched_histogram_bounds_fail_closed() {
    let storage = InMemoryStorage::new();
    let mut wrong_bounds = bounds();
    wrong_bounds.push(120_000);
    let mut ttft = vec![0_u64; wrong_bounds.len() + 1];
    let last = ttft.len() - 1;
    ttft[last] = 5;
    let key = KeyOpsWire::new(
        "uk-1".to_owned(),
        vec![ServedCountWire::new(
            "muse-large".to_owned(),
            ServedStatusWire::Completed,
            7,
        )],
        vec![],
        vec![],
        vec![],
        vec![OpsHistogramWire::new("muse-large".to_owned(), ttft)],
        vec![],
    );
    let ops = OpsReportWire::new("boot-a".to_owned(), wrong_bounds, vec![key]);
    ingest_ops(&storage, NOW, &request_with_ops(ops))
        .await
        .unwrap();
    assert_eq!(
        histogram_count(&storage, "ocp_ttft_ms", "muse-large").await,
        0.0,
        "case=histogram-skipped"
    );
    assert_eq!(
        metric_sum(
            &storage,
            "ocp_upstream_requests_total",
            "model",
            "muse-large"
        )
        .await,
        7.0,
        "case=counters-still-ingested"
    );
}
