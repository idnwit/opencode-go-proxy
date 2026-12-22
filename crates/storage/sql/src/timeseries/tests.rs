use ocp_metrics_engine::{
    Aggregation, IngestPoint, Label, LabelMatcher, LabelSet, MetricName, RangeQuery, Resolution,
    SampleValue, SeriesKey,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};

use super::QUERY_SERIES_CHUNK;
use super::compact::COMPACT_CHUNK_ROWS;
use crate::SqlStorage;

const TTL_S: u64 = 7 * 86_400;

fn point(user: &str, timestamp_unix_s: u64, value: u64) -> IngestPoint {
    let labels = LabelSet::new(vec![Label::new("user_id", user).expect("label")]).expect("labels");
    IngestPoint {
        series: SeriesKey::new(MetricName::new("requests_total").expect("metric"), labels),
        timestamp_unix_s,
        value: SampleValue::Counter(value),
    }
}

fn sum_query(matchers: Vec<LabelMatcher>, resolution: Resolution, to_unix_s: u64) -> RangeQuery {
    RangeQuery {
        metric: MetricName::new("requests_total").expect("metric"),
        matchers,
        from_unix_s: 0,
        to_unix_s,
        resolution: Some(resolution),
        group_by: Vec::new(),
        aggregation: Aggregation::Sum,
    }
}

async fn raw(storage: &SqlStorage, sql: &str) {
    let mut db = storage.db();
    toasty::sql::query(sql)
        .exec(&mut db)
        .await
        .expect("raw sql");
}

async fn total(storage: &SqlStorage, resolution: Resolution, to_unix_s: u64) -> f64 {
    let streams = storage
        .query_range(&sum_query(Vec::new(), resolution, to_unix_s))
        .await
        .expect("query");
    streams
        .iter()
        .flat_map(|stream| &stream.points)
        .map(|point| point.value)
        .sum()
}

#[tokio::test]
async fn range_query_never_loads_samples_of_unmatched_series() {
    let storage = SqlStorage::in_memory().await.expect("schema");
    storage
        .ingest_batch("b", 60, &[point("alice", 60, 3), point("bob", 60, 4)])
        .await
        .expect("ingest");
    // An unreadable row proves whether the adapter materializes it.
    raw(
        &storage,
        "UPDATE ts_samples SET count = 'unreadable' WHERE series_id =
         (SELECT series_id FROM ts_series WHERE canonical_key LIKE '%bob%')",
    )
    .await;
    let matchers = vec![LabelMatcher::Eq("user_id".to_owned(), "alice".to_owned())];
    let streams = storage
        .query_range(&sum_query(matchers, Resolution::Minute, 120))
        .await
        .expect("only matched series are read");
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].points.len(), 1);
    assert_eq!(streams[0].points[0].value, 3.0);
}

#[tokio::test]
async fn range_query_covers_more_series_than_one_bind_chunk() {
    let storage = SqlStorage::in_memory().await.expect("schema");
    let series = QUERY_SERIES_CHUNK + 1;
    let ids = format!(
        "WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM ids WHERE n < {series})"
    );
    raw(
        &storage,
        &format!(
            "INSERT INTO ts_series (series_id, metric, canonical_key, labels_encoded)
             {ids} SELECT 's' || n, 'requests_total', 's' || n, '' FROM ids"
        ),
    )
    .await;
    raw(
        &storage,
        &format!(
            "INSERT INTO ts_samples
             (resolution, bucket_ts, series_id, kind, count, counter_value, payload)
             {ids} SELECT '1m', 60, 's' || n, 'counter', 1, 1, '' FROM ids"
        ),
    )
    .await;
    assert_eq!(
        total(&storage, Resolution::Minute, 120).await,
        series as f64
    );
}

#[tokio::test]
async fn failed_compaction_step_keeps_earlier_steps_without_losing_samples() {
    let storage = SqlStorage::in_memory().await.expect("schema");
    let now = 1_700_000_000_u64;
    let old = now - 1_800;
    storage
        .ingest_batch(
            "b",
            old,
            &[point("alice", old, 3), point("alice", old + 60, 4)],
        )
        .await
        .expect("ingest");
    // A corrupt, long-expired 5m row fails the second ladder step.
    raw(
        &storage,
        "INSERT INTO ts_samples
         (resolution, bucket_ts, series_id, kind, count, counter_value, payload)
         VALUES ('5m', 0, 'corrupt', 'mystery', 1, 1, '')",
    )
    .await;
    assert_eq!(
        storage.compact_and_prune(now, TTL_S).await.err(),
        Some(StorageError::Unavailable)
    );
    assert_eq!(total(&storage, Resolution::Minute, now).await, 0.0);
    assert_eq!(total(&storage, Resolution::FiveMinutes, now).await, 7.0);

    raw(
        &storage,
        "DELETE FROM ts_samples WHERE series_id = 'corrupt'",
    )
    .await;
    storage
        .compact_and_prune(now, TTL_S)
        .await
        .expect("next pass resumes");
    let mut sum = 0.0;
    for resolution in [
        Resolution::Minute,
        Resolution::FiveMinutes,
        Resolution::ThirtyMinutes,
        Resolution::Hour,
        Resolution::Day,
    ] {
        sum += total(&storage, resolution, now).await;
    }
    assert_eq!(sum, 7.0, "case=conserved-after-resume");
}

async fn scalar(storage: &SqlStorage, sql: &str) -> i64 {
    let mut db = storage.db();
    let rows = toasty::sql::query(sql)
        .exec(&mut db)
        .await
        .expect("scalar sql");
    match rows[0].as_record().expect("record").as_slice()[0] {
        toasty::stmt::Value::I64(value) => value,
        ref other => panic!("unexpected scalar: {other:?}"),
    }
}

/// Chunks split one target bucket, so partial roll-ups must merge: a failure
/// in the last chunk keeps the committed ones and never changes the total.
#[tokio::test]
async fn compaction_commits_per_chunk_and_conserves_samples_across_a_failure() {
    let storage = SqlStorage::in_memory().await.expect("schema");
    let now = 1_700_000_000_u64;
    let bucket = 1_699_990_200_u64;
    let rows = COMPACT_CHUNK_ROWS * 2 + 1;
    let points: Vec<IngestPoint> = (0..rows)
        .map(|n| point(&format!("u{}", n / 5), bucket + (n % 5) as u64 * 60, 1))
        .collect();
    storage
        .ingest_batch("b", bucket, &points)
        .await
        .expect("ingest");
    let last = "(bucket_ts, series_id) = (SELECT bucket_ts, series_id FROM ts_samples
                WHERE resolution = '1m' ORDER BY bucket_ts DESC, series_id DESC LIMIT 1)";
    raw(
        &storage,
        &format!("UPDATE ts_samples SET kind = 'mystery' WHERE {last}"),
    )
    .await;
    assert_eq!(
        storage.compact_and_prune(now, TTL_S).await.err(),
        Some(StorageError::Unavailable)
    );
    let sum = "SELECT SUM(counter_value) FROM ts_samples";
    let fine = "SELECT COUNT(*) FROM ts_samples WHERE resolution = '1m'";
    assert_eq!(scalar(&storage, fine).await, 1, "case=earlier-chunks-kept");
    assert_eq!(scalar(&storage, sum).await, rows as i64, "case=no-loss");

    raw(
        &storage,
        "UPDATE ts_samples SET kind = 'counter' WHERE kind = 'mystery'",
    )
    .await;
    let report = storage
        .compact_and_prune(now, TTL_S)
        .await
        .expect("next pass resumes");
    assert!(report.rolled_up >= 1, "report={report:?}");
    assert_eq!(scalar(&storage, fine).await, 0, "case=resumed");
    assert_eq!(scalar(&storage, sum).await, rows as i64, "case=conserved");
}
