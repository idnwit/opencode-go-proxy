//! `OpsCheckpointStore` integration tests over the in-memory adapter:
//! checkpoint round-trip, atomic batch application, and replay dedupe.

mod util;

use ocp_metrics_engine::{IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey};
use ocp_storage_contract::{OpsCheckpoint, OpsCheckpointStore};
use ocp_storage_inmem::InMemoryStorage;
use util::block_on;

fn counter_point(key_id: &str, value: u64) -> IngestPoint {
    let labels = LabelSet::new(vec![Label::new("upstream_key_id", key_id).unwrap()]).unwrap();
    IngestPoint {
        series: SeriesKey::new(
            MetricName::new("ocp_upstream_requests_total").unwrap(),
            labels,
        ),
        timestamp_unix_s: 1_700_100_000,
        value: SampleValue::Counter(value),
    }
}

#[test]
fn checkpoint_round_trip_and_update() {
    let storage = InMemoryStorage::new();
    let applied = block_on(storage.ingest_ops_batch(
        "batch-1",
        1_700_100_000,
        &[counter_point("uk-1", 5)],
        &[OpsCheckpoint::new(
            "uk-1".to_owned(),
            "boot-a".to_owned(),
            "v1".to_owned(),
        )],
    ))
    .expect("ingest");
    assert!(applied, "case=first-applied");
    let loaded = block_on(storage.load_ops_checkpoints()).expect("load");
    assert_eq!(loaded.len(), 1, "case=stored");
    assert_eq!(loaded[0].boot_id(), "boot-a", "case=boot");

    block_on(storage.ingest_ops_batch(
        "batch-2",
        1_700_100_060,
        &[],
        &[OpsCheckpoint::new(
            "uk-1".to_owned(),
            "boot-b".to_owned(),
            "v2".to_owned(),
        )],
    ))
    .expect("update");
    let loaded = block_on(storage.load_ops_checkpoints()).expect("reload");
    assert_eq!(loaded.len(), 1, "case=one-row");
    assert_eq!(loaded[0].boot_id(), "boot-b", "case=replaced");
    assert_eq!(loaded[0].payload(), "v2", "case=payload");
}

#[test]
fn replayed_batch_id_mutates_nothing() {
    let storage = InMemoryStorage::new();
    let points = [counter_point("uk-1", 5)];
    let checkpoints = [OpsCheckpoint::new(
        "uk-1".to_owned(),
        "boot-a".to_owned(),
        "v1".to_owned(),
    )];
    assert!(
        block_on(storage.ingest_ops_batch("batch-1", 1_700_100_000, &points, &checkpoints))
            .expect("first"),
        "case=first"
    );
    let corrupted = [OpsCheckpoint::new(
        "uk-1".to_owned(),
        "boot-a".to_owned(),
        "corrupt".to_owned(),
    )];
    assert!(
        !block_on(storage.ingest_ops_batch("batch-1", 1_700_100_000, &points, &corrupted))
            .expect("replay"),
        "case=replay-rejected"
    );
    let loaded = block_on(storage.load_ops_checkpoints()).expect("load");
    assert_eq!(loaded[0].payload(), "v1", "case=untouched");
}
