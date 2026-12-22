//! Lost-update checks against real PostgreSQL and MySQL servers.
//!
//! Ignored by default because they need a server. Point each URL at an empty
//! throwaway database and run
//! `cargo test -p ocp-storage-sql --test remote_concurrency -- --ignored`.
#![cfg(any(feature = "postgresql", feature = "mysql"))]

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_metrics_engine::{
    Aggregation, IngestPoint, Label, LabelSet, MetricName, RangeQuery, Resolution, SampleValue,
    SeriesKey,
};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{TimeSeriesStore, UsageGroup, UsageQuery, UsageRollupDelta, UsageStore};
use ocp_storage_sql::SqlStorage;

const WRITERS: u64 = 8;
const BATCHES: u64 = 25;
/// Rotating the key keeps first-insert races happening, not only updates.
const KEYS: u64 = 5;
const NOW: u64 = 1_700_000_000;
const TTL_S: u64 = 7 * 86_400;

fn delta(model: &str) -> UsageRollupDelta {
    UsageRollupDelta::new(
        "2023-11-14".to_owned(),
        UserId::new("alice"),
        DownstreamKeyId::new("dk"),
        Some(model.to_owned()),
        ProtocolFamily::OpenAiChatCompletions,
        1,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    )
}

fn point(series: u64, timestamp_unix_s: u64) -> IngestPoint {
    IngestPoint {
        series: SeriesKey::new(
            MetricName::new("requests_total").expect("metric"),
            LabelSet::new(vec![
                Label::new("model", format!("m{series}")).expect("label"),
            ])
            .expect("labels"),
        ),
        timestamp_unix_s,
        value: SampleValue::Counter(1),
    }
}

async fn rollups_survive_concurrent_writers(storage: &SqlStorage) {
    let mut writers = Vec::new();
    for writer in 0..WRITERS {
        let storage = storage.clone();
        writers.push(tokio::spawn(async move {
            for batch in 0..BATCHES {
                let deltas = [delta(&format!("m{}", batch % KEYS)), delta("shared")];
                storage
                    .upsert_usage_rollups(&format!("r-{writer}-{batch}"), &deltas)
                    .await
                    .expect("rollup batch");
            }
        }));
    }
    for writer in writers {
        writer.await.expect("writer");
    }
    let query = UsageQuery::new(None, 0, (NOW + 86_400) * 1_000, UsageGroup::Model).expect("query");
    let rows = storage.query_usage(&query).await.expect("query");
    let total: u64 = rows.iter().map(|row| row.requests()).sum();
    assert_eq!(total, WRITERS * BATCHES * 2, "case=rollups");
}

/// Writers add late points to closed minutes while compaction rolls them up.
async fn samples_survive_concurrent_writers_and_compaction(storage: &SqlStorage) {
    let mut tasks = Vec::new();
    for writer in 0..WRITERS {
        let storage = storage.clone();
        tasks.push(tokio::spawn(async move {
            for batch in 0..BATCHES {
                let old = NOW - 3_000 + (batch % KEYS) * 60;
                let points: Vec<IngestPoint> = (0..KEYS)
                    .flat_map(|series| [point(series, old), point(series, NOW)])
                    .collect();
                storage
                    .ingest_batch(&format!("t-{writer}-{batch}"), NOW, &points)
                    .await
                    .expect("ingest batch");
            }
        }));
    }
    let compactor = storage.clone();
    tasks.push(tokio::spawn(async move {
        for _ in 0..BATCHES {
            compactor
                .compact_and_prune(NOW, TTL_S)
                .await
                .expect("compaction");
        }
    }));
    for task in tasks {
        task.await.expect("task");
    }
    let mut total = 0.0;
    for resolution in [
        Resolution::Minute,
        Resolution::FiveMinutes,
        Resolution::ThirtyMinutes,
        Resolution::Hour,
        Resolution::Day,
    ] {
        let query = RangeQuery {
            metric: MetricName::new("requests_total").expect("metric"),
            matchers: Vec::new(),
            from_unix_s: 0,
            to_unix_s: NOW + 86_400,
            resolution: Some(resolution),
            group_by: Vec::new(),
            aggregation: Aggregation::Sum,
        };
        let streams = storage.query_range(&query).await.expect("range");
        total += streams
            .iter()
            .flat_map(|stream| &stream.points)
            .map(|point| point.value)
            .sum::<f64>();
    }
    assert_eq!(total, (WRITERS * BATCHES * KEYS * 2) as f64, "case=samples");
}

async fn check(url_variable: &str) {
    let url = std::env::var(url_variable)
        .unwrap_or_else(|_| panic!("set {url_variable} to an empty throwaway database"));
    let storage = SqlStorage::open(&url).await.expect("open");
    rollups_survive_concurrent_writers(&storage).await;
    samples_survive_concurrent_writers_and_compaction(&storage).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs OCP_TEST_POSTGRES_URL"]
async fn postgres_never_loses_concurrent_increments() {
    check("OCP_TEST_POSTGRES_URL").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs OCP_TEST_MYSQL_URL"]
async fn mysql_never_loses_concurrent_increments() {
    check("OCP_TEST_MYSQL_URL").await;
}
