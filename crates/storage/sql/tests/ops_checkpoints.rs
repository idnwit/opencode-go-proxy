#![cfg(feature = "sqlite")]

//! `OpsCheckpointStore` integration tests over durable SQLite: checkpoint
//! persistence across reopen, atomic batch-plus-checkpoint application, and
//! redelivery dedupe.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use ocp_metrics_engine::{IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey};
use ocp_storage_contract::{OpsCheckpoint, OpsCheckpointStore};
use ocp_storage_sql::SqlStorage;

struct TempDb {
    path: PathBuf,
}

impl TempDb {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        Self {
            path: std::env::temp_dir().join(format!(
                "ocp-ops-ckpt-{}-{label}-{nanos}.sqlite",
                std::process::id()
            )),
        }
    }

    fn uri(&self) -> String {
        format!("sqlite:{}", self.path.display())
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = self.path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }
    }
}

fn counter_point(metric: &str, key_id: &str, value: u64) -> IngestPoint {
    let labels = LabelSet::new(vec![Label::new("upstream_key_id", key_id).unwrap()]).unwrap();
    IngestPoint {
        series: SeriesKey::new(MetricName::new(metric).unwrap(), labels),
        timestamp_unix_s: 1_700_100_000,
        value: SampleValue::Counter(value),
    }
}

#[tokio::test]
async fn checkpoints_persist_across_reopen() {
    let temp = TempDb::new("reopen");
    let storage = SqlStorage::open(&temp.uri()).await.expect("open");
    let applied = storage
        .ingest_ops_batch(
            "batch-1",
            1_700_100_000,
            &[counter_point("ocp_upstream_requests_total", "uk-1", 5)],
            &[OpsCheckpoint::new(
                "uk-1".to_owned(),
                format!("boot-{}", "x".repeat(68)),
                "{\"key_id\":\"uk-1\"}".to_owned(),
            )],
        )
        .await
        .expect("ingest");
    assert!(applied, "case=new-batch");
    drop(storage);

    let reopened = SqlStorage::open(&temp.uri()).await.expect("reopen");
    let checkpoints = reopened.load_ops_checkpoints().await.expect("load");
    assert_eq!(checkpoints.len(), 1, "case=persisted");
    assert_eq!(checkpoints[0].key_id(), "uk-1", "case=key");
    assert_eq!(
        checkpoints[0].boot_id().len(),
        73,
        "case=long-boot-id-persisted"
    );

    // An update replaces the checkpoint in place.
    let applied = reopened
        .ingest_ops_batch(
            "batch-2",
            1_700_100_060,
            &[],
            &[OpsCheckpoint::new(
                "uk-1".to_owned(),
                "boot-b".to_owned(),
                "{}".to_owned(),
            )],
        )
        .await
        .expect("update");
    assert!(applied, "case=second-batch");
    let checkpoints = reopened.load_ops_checkpoints().await.expect("reload");
    assert_eq!(checkpoints.len(), 1, "case=still-one-row");
    assert_eq!(checkpoints[0].boot_id(), "boot-b", "case=replaced");
}

#[tokio::test]
async fn redelivered_batch_applies_neither_points_nor_checkpoints() {
    let temp = TempDb::new("dedupe");
    let storage = SqlStorage::open(&temp.uri()).await.expect("open");
    let points = [counter_point("ocp_upstream_requests_total", "uk-1", 5)];
    let checkpoints = [OpsCheckpoint::new(
        "uk-1".to_owned(),
        "boot-a".to_owned(),
        "v1".to_owned(),
    )];
    assert!(
        storage
            .ingest_ops_batch("batch-1", 1_700_100_000, &points, &checkpoints)
            .await
            .expect("first"),
        "case=first-applied"
    );
    let replay_checkpoints = [OpsCheckpoint::new(
        "uk-1".to_owned(),
        "boot-a".to_owned(),
        "v2-corrupted".to_owned(),
    )];
    assert!(
        !storage
            .ingest_ops_batch("batch-1", 1_700_100_000, &points, &replay_checkpoints)
            .await
            .expect("replay"),
        "case=replay-rejected"
    );
    let loaded = storage.load_ops_checkpoints().await.expect("load");
    assert_eq!(loaded[0].payload(), "v1", "case=checkpoint-untouched");
}
