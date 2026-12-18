#![cfg(feature = "sqlite")]

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ocp_kernel_timeseries::{
    Aggregation, DataPoint, GaugeAggregate, HistogramValue, IngestPoint, Label, LabelMatcher,
    LabelSet, MetricName, RangeQuery, Resolution, RetentionPolicy, SampleValue, SeriesKey,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};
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
                "ocp-ts-{}-{label}-{nanos}.sqlite",
                std::process::id()
            )),
        }
    }

    fn path(&self) -> &Path {
        &self.path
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

fn series(metric: &str, pairs: &[(&str, &str)]) -> SeriesKey {
    let labels = pairs
        .iter()
        .map(|(k, v)| Label::new(k, v).expect("valid label"))
        .collect();
    SeriesKey::new(
        MetricName::new(metric).expect("valid metric"),
        LabelSet::new(labels).expect("valid label set"),
    )
}

fn counter_pt(metric: &str, pairs: &[(&str, &str)], ts: u64, val: u64) -> IngestPoint {
    IngestPoint {
        series: series(metric, pairs),
        timestamp_unix_s: ts,
        value: SampleValue::Counter(val),
    }
}

fn gauge_pt(metric: &str, pairs: &[(&str, &str)], ts: u64, val: f64) -> IngestPoint {
    IngestPoint {
        series: series(metric, pairs),
        timestamp_unix_s: ts,
        value: SampleValue::Gauge(GaugeAggregate::single(val, ts)),
    }
}

fn hist_pt(
    metric: &str,
    pairs: &[(&str, &str)],
    ts: u64,
    bounds: Vec<u64>,
    counts: Vec<u64>,
    sum: u64,
    count: u64,
) -> IngestPoint {
    IngestPoint {
        series: series(metric, pairs),
        timestamp_unix_s: ts,
        value: SampleValue::Histogram(
            HistogramValue::new(bounds, counts, sum, count).expect("valid histogram"),
        ),
    }
}

fn query(
    metric: &str,
    matchers: Vec<LabelMatcher>,
    from: u64,
    to: u64,
    resolution: Option<Resolution>,
    group_by: Vec<&str>,
    aggregation: Aggregation,
) -> RangeQuery {
    RangeQuery::new(
        MetricName::new(metric).expect("valid metric"),
        matchers,
        from,
        to,
        resolution,
        group_by.into_iter().map(str::to_owned).collect(),
        aggregation,
    )
    .expect("valid query")
}

#[tokio::test]
async fn ingest_batch_is_idempotent_and_merges_within_minute_bucket() {
    let storage = SqlStorage::in_memory().await.expect("in-memory sqlite");

    let pts = vec![
        counter_pt("ocp_requests_total", &[("provider", "p1")], 125, 4),
        counter_pt("ocp_requests_total", &[("provider", "p1")], 179, 6),
    ];
    assert!(
        storage
            .ingest_batch("batch-1", 200, &pts)
            .await
            .expect("first ingest")
    );
    assert!(
        !storage
            .ingest_batch("batch-1", 205, &pts)
            .await
            .expect("duplicate ingest returns false")
    );

    let pts2 = vec![counter_pt(
        "ocp_requests_total",
        &[("provider", "p1")],
        140,
        5,
    )];
    assert!(
        storage
            .ingest_batch("batch-2", 210, &pts2)
            .await
            .expect("second batch")
    );

    let streams = storage
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            0,
            300,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("query");
    assert_eq!(streams.len(), 1);
    assert_eq!(
        streams[0].points,
        vec![DataPoint {
            timestamp_unix_s: 120,
            value: 15.0,
        }]
    );

    let empty_id = storage.ingest_batch("", 200, &pts).await;
    assert!(matches!(empty_id, Err(StorageError::InvalidInput)));
    let oversized_id = storage.ingest_batch(&"x".repeat(129), 200, &pts).await;
    assert!(matches!(oversized_id, Err(StorageError::InvalidInput)));
}

#[tokio::test]
async fn ingest_batch_rolls_back_atomically_on_incompatible_merge() {
    let storage = SqlStorage::in_memory().await.expect("in-memory sqlite");

    assert!(
        storage
            .ingest_batch(
                "seed",
                100,
                &[counter_pt(
                    "ocp_requests_total",
                    &[("provider", "p1")],
                    65,
                    10
                )],
            )
            .await
            .expect("seed")
    );

    // First point is valid (new series p2), second point conflicts with existing counter on p1.
    let bad_batch = vec![
        counter_pt("ocp_requests_total", &[("provider", "p2")], 125, 7),
        gauge_pt("ocp_requests_total", &[("provider", "p1")], 70, 3.5),
    ];
    let err = storage
        .ingest_batch("batch-bad", 150, &bad_batch)
        .await
        .expect_err("incompatible merge must fail");
    assert_eq!(err, StorageError::InvalidInput);

    // Intra-batch incompatible merge must also roll back cleanly.
    let intra_bad = vec![
        counter_pt("ocp_requests_total", &[("provider", "p3")], 185, 2),
        hist_pt(
            "ocp_requests_total",
            &[("provider", "p3")],
            190,
            vec![10, 50],
            vec![1, 0, 0],
            10,
            1,
        ),
    ];
    let err2 = storage
        .ingest_batch("batch-intra-bad", 200, &intra_bad)
        .await
        .expect_err("intra-batch mismatch must fail");
    assert_eq!(err2, StorageError::InvalidInput);

    // Neither p2 nor p3 was persisted, and p1 remains 10.
    let streams = storage
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            0,
            300,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("query");
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].labels.get("provider"), Some("p1"));
    assert_eq!(streams[0].points[0].value, 10.0);

    // Failed batch_id "batch-bad" was not committed, so retrying with valid data succeeds.
    assert!(
        storage
            .ingest_batch(
                "batch-bad",
                210,
                &[counter_pt(
                    "ocp_requests_total",
                    &[("provider", "p2")],
                    125,
                    7
                )],
            )
            .await
            .expect("retry after rollback succeeds")
    );
}

#[tokio::test]
async fn counter_gauge_histogram_persist_and_reopen_sqlite_file() {
    let temp = TempDb::new("persist");
    let tricky_val = r#"v\with"special=chars, and spaces"#;

    {
        let storage = SqlStorage::open(&temp.uri()).await.expect("open fresh");
        let pts = vec![
            counter_pt("ocp_requests_total", &[("note", tricky_val)], 60, 42),
            gauge_pt("ocp_upstream_pool_keys", &[("provider", "p1")], 60, 10.0),
            gauge_pt("ocp_upstream_pool_keys", &[("provider", "p1")], 90, 20.0),
            hist_pt(
                "ocp_ttft_ms",
                &[("model", "m1")],
                60,
                vec![100, 500],
                vec![5, 5, 0],
                2_000,
                10,
            ),
        ];
        assert!(
            storage
                .ingest_batch("persist-1", 100, &pts)
                .await
                .expect("ingest")
        );
    }

    let reopened = SqlStorage::open(&temp.uri()).await.expect("reopen");

    let counter_streams = reopened
        .query_range(&query(
            "ocp_requests_total",
            vec![LabelMatcher::Eq("note".into(), tricky_val.into())],
            0,
            180,
            Some(Resolution::Minute),
            vec!["note"],
            Aggregation::Sum,
        ))
        .await
        .expect("counter query");
    assert_eq!(counter_streams.len(), 1);
    assert_eq!(counter_streams[0].labels.get("note"), Some(tricky_val));
    assert_eq!(counter_streams[0].points[0].value, 42.0);

    let gauge_avg = reopened
        .query_range(&query(
            "ocp_upstream_pool_keys",
            vec![],
            0,
            180,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Avg,
        ))
        .await
        .expect("gauge avg");
    assert_eq!(gauge_avg[0].points[0].value, 15.0);

    let gauge_min = reopened
        .query_range(&query(
            "ocp_upstream_pool_keys",
            vec![],
            0,
            180,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Min,
        ))
        .await
        .expect("gauge min");
    assert_eq!(gauge_min[0].points[0].value, 10.0);

    let gauge_max = reopened
        .query_range(&query(
            "ocp_upstream_pool_keys",
            vec![],
            0,
            180,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Max,
        ))
        .await
        .expect("gauge max");
    assert_eq!(gauge_max[0].points[0].value, 20.0);

    let gauge_sum = reopened
        .query_range(&query(
            "ocp_upstream_pool_keys",
            vec![],
            0,
            180,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("gauge sum");
    assert_eq!(gauge_sum[0].points[0].value, 20.0);

    let hist_p95 = reopened
        .query_range(&query(
            "ocp_ttft_ms",
            vec![],
            0,
            180,
            Some(Resolution::Minute),
            vec!["model"],
            Aggregation::Quantile(0.95),
        ))
        .await
        .expect("hist p95");
    assert!((hist_p95[0].points[0].value - 460.0).abs() < 1e-6);
}

#[tokio::test]
async fn query_range_filters_groups_and_reduces_all_aggregations() {
    let storage = SqlStorage::in_memory().await.expect("in-memory sqlite");

    let pts = vec![
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p1"), ("model", "m1")],
            60,
            120,
        ),
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p1"), ("model", "m2")],
            60,
            60,
        ),
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p2"), ("model", "m1")],
            60,
            240,
        ),
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p3"), ("model", "m1")],
            60,
            999,
        ),
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p1"), ("model", "m1")],
            120,
            300,
        ),
        // Histogram across two series + empty bucket at t=120
        hist_pt(
            "ocp_request_duration_ms",
            &[("provider", "p1")],
            60,
            vec![100, 500],
            vec![2, 3, 0],
            1_100,
            5,
        ),
        hist_pt(
            "ocp_request_duration_ms",
            &[("provider", "p2")],
            60,
            vec![100, 500],
            vec![3, 2, 0],
            900,
            5,
        ),
        hist_pt(
            "ocp_request_duration_ms",
            &[("provider", "p1")],
            120,
            vec![100, 500],
            vec![0, 0, 0],
            0,
            0,
        ),
    ];
    assert!(
        storage
            .ingest_batch("q-1", 200, &pts)
            .await
            .expect("ingest")
    );

    let matchers = vec![LabelMatcher::In(
        "provider".into(),
        vec!["p1".into(), "p2".into()],
    )];

    // Sum grouped by provider -> deterministic order: p1, p2
    let summed = storage
        .query_range(&query(
            "ocp_tokens_total",
            matchers.clone(),
            60,
            180,
            None,
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("sum");
    assert_eq!(summed.len(), 2);
    assert_eq!(summed[0].labels.get("provider"), Some("p1"));
    assert_eq!(
        summed[0].points,
        vec![
            DataPoint {
                timestamp_unix_s: 60,
                value: 180.0
            },
            DataPoint {
                timestamp_unix_s: 120,
                value: 300.0
            },
        ]
    );
    assert_eq!(summed[1].labels.get("provider"), Some("p2"));
    assert_eq!(
        summed[1].points,
        vec![DataPoint {
            timestamp_unix_s: 60,
            value: 240.0
        }]
    );

    // Avg without group_by collapses all matching series at each bucket
    let avg_all = storage
        .query_range(&query(
            "ocp_tokens_total",
            matchers.clone(),
            60,
            180,
            None,
            vec![],
            Aggregation::Avg,
        ))
        .await
        .expect("avg");
    assert_eq!(avg_all.len(), 1);
    assert!(avg_all[0].labels.is_empty());
    // t=60: (120 + 60 + 240) / 3 = 140.0
    assert_eq!(avg_all[0].points[0].value, 140.0);

    let min_all = storage
        .query_range(&query(
            "ocp_tokens_total",
            matchers.clone(),
            60,
            180,
            None,
            vec![],
            Aggregation::Min,
        ))
        .await
        .expect("min");
    assert_eq!(min_all[0].points[0].value, 60.0);

    let max_all = storage
        .query_range(&query(
            "ocp_tokens_total",
            matchers.clone(),
            60,
            180,
            None,
            vec![],
            Aggregation::Max,
        ))
        .await
        .expect("max");
    assert_eq!(max_all[0].points[0].value, 240.0);

    // Rate over 1m bucket (60s): (120 + 60 + 240) / 60 = 7.0 req/s
    let rate_all = storage
        .query_range(&query(
            "ocp_tokens_total",
            matchers,
            60,
            180,
            None,
            vec![],
            Aggregation::Rate,
        ))
        .await
        .expect("rate");
    assert_eq!(rate_all[0].points[0].value, 7.0);

    // Cross-series histogram quantile merges [2,3,0] + [3,2,0] = [5,5,0] -> p50 = 100.0; empty t=120 omitted
    let q50 = storage
        .query_range(&query(
            "ocp_request_duration_ms",
            vec![],
            60,
            180,
            None,
            vec![],
            Aggregation::Quantile(0.5),
        ))
        .await
        .expect("quantile");
    assert_eq!(q50.len(), 1);
    assert_eq!(q50[0].points.len(), 1);
    assert_eq!(q50[0].points[0].timestamp_unix_s, 60);
    assert!((q50[0].points[0].value - 100.0).abs() < 1e-6);

    // Quantile on counter fails with InvalidInput
    let bad_q = storage
        .query_range(&query(
            "ocp_tokens_total",
            vec![],
            60,
            180,
            None,
            vec![],
            Aggregation::Quantile(0.5),
        ))
        .await;
    assert!(matches!(bad_q, Err(StorageError::InvalidInput)));
}

#[tokio::test]
async fn compact_and_prune_rolls_up_multi_window_and_prunes_retention_and_batches() {
    let storage = SqlStorage::in_memory().await.expect("in-memory sqlite");

    // 2024-02-01T00:00:00Z = 1_706_745_600
    let feb_01 = 1_706_745_600_u64;
    let feb_02 = feb_01 + 86_400;
    let mar_05 = 1_709_596_800_u64; // 2024-03-05T00:00:00Z (after leap-year Feb 2024)

    // Two 1m buckets in hour 0, one 1m bucket in hour 1, plus one open 1m bucket at feb_01 + 7_200
    let pts1 = vec![
        counter_pt("ocp_requests_total", &[("provider", "p1")], feb_01, 10),
        counter_pt("ocp_requests_total", &[("provider", "p1")], feb_01 + 60, 15),
        counter_pt(
            "ocp_requests_total",
            &[("provider", "p1")],
            feb_01 + 3_600,
            20,
        ),
        counter_pt(
            "ocp_requests_total",
            &[("provider", "p1")],
            feb_01 + 7_200,
            99,
        ),
        gauge_pt("ocp_upstream_pool_keys", &[("provider", "p1")], feb_01, 4.0),
        gauge_pt(
            "ocp_upstream_pool_keys",
            &[("provider", "p1")],
            feb_01 + 60,
            8.0,
        ),
        hist_pt(
            "ocp_ttft_ms",
            &[("provider", "p1")],
            feb_01,
            vec![100, 500],
            vec![2, 0, 0],
            100,
            2,
        ),
        hist_pt(
            "ocp_ttft_ms",
            &[("provider", "p1")],
            feb_01 + 60,
            vec![100, 500],
            vec![0, 2, 0],
            600,
            2,
        ),
    ];
    assert!(
        storage
            .ingest_batch("b-old", feb_01 + 100, &pts1)
            .await
            .expect("ingest b-old")
    );
    assert!(
        storage
            .ingest_batch(
                "b-fresh",
                feb_01 + 7_200,
                &[counter_pt(
                    "ocp_requests_total",
                    &[("provider", "p1")],
                    feb_01 + 7_200,
                    1,
                )],
            )
            .await
            .expect("ingest b-fresh")
    );

    // Step 1: Compact 1m -> 1h at now = feb_01 + 7_200 with minute_secs = 0 (hours >= 7_200s stays open for 1m at 7_200).
    let policy_1m = RetentionPolicy {
        minute_secs: 0,
        hour_secs: 100_000,
        day_secs: 100_000_000,
        month_secs: None,
    };
    let report1 = storage
        .compact_and_prune(feb_01 + 7_200, &policy_1m, 3_600)
        .await
        .expect("compact 1m -> 1h");
    // 7 closed 1m rows rolled up (3 counter + 2 gauge + 2 hist), open counter at +7_200 kept!
    assert_eq!(report1.rolled_up, 7);
    assert_eq!(report1.pruned_samples, 7);
    // "b-old" (ingested at +100 <= +7_200 - 3_600) was pruned; "b-fresh" kept.
    assert_eq!(report1.pruned_batches, 1);

    // "b-old" was pruned so ingesting with id "b-old" is accepted again; "b-fresh" still dedupes.
    assert!(
        !storage
            .ingest_batch("b-fresh", feb_01 + 7_210, &[])
            .await
            .expect("b-fresh still deduped")
    );
    assert!(
        storage
            .ingest_batch("b-old", feb_01 + 7_210, &[])
            .await
            .expect("b-old pruned from dedupe table")
    );

    // Verify 1h buckets exist and merged properly, and open 1m bucket at +7_200 remained at 1m.
    let hourly = storage
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            feb_01,
            feb_01 + 10_000,
            Some(Resolution::Hour),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("hourly query");
    assert_eq!(
        hourly[0].points,
        vec![
            DataPoint {
                timestamp_unix_s: feb_01,
                value: 25.0
            },
            DataPoint {
                timestamp_unix_s: feb_01 + 3_600,
                value: 20.0
            },
        ]
    );

    let open_minute = storage
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            feb_01,
            feb_01 + 10_000,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("open 1m query");
    assert_eq!(
        open_minute[0].points,
        vec![DataPoint {
            timestamp_unix_s: feb_01 + 7_200,
            value: 100.0
        }]
    );

    // Step 2: Advance to feb_02 so 1h buckets roll up into 1d.
    let policy_1h = RetentionPolicy {
        minute_secs: 0,
        hour_secs: 0,
        day_secs: 100_000_000,
        month_secs: None,
    };
    let report2 = storage
        .compact_and_prune(feb_02, &policy_1h, 100_000)
        .await
        .expect("compact 1h -> 1d");
    assert!(report2.rolled_up >= 5);

    let daily = storage
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            feb_01,
            feb_02 + 86_400,
            Some(Resolution::Day),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("daily query");
    assert_eq!(
        daily[0].points,
        vec![DataPoint {
            timestamp_unix_s: feb_01,
            value: 145.0
        }]
    );

    // Step 3: Advance to mar_05 (after leap-year Feb 2024) so 1d rolls up into 1mo (feb_01).
    let policy_1d = RetentionPolicy {
        minute_secs: 0,
        hour_secs: 0,
        day_secs: 0,
        month_secs: None,
    };
    storage
        .compact_and_prune(mar_05, &policy_1d, 10_000_000)
        .await
        .expect("compact 1d -> 1mo");

    let monthly = storage
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            feb_01,
            mar_05,
            Some(Resolution::Month),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("monthly query");
    assert_eq!(
        monthly[0].points,
        vec![DataPoint {
            timestamp_unix_s: feb_01,
            value: 145.0
        }]
    );

    let monthly_hist = storage
        .query_range(&query(
            "ocp_ttft_ms",
            vec![],
            feb_01,
            mar_05,
            Some(Resolution::Month),
            vec!["provider"],
            Aggregation::Quantile(0.5),
        ))
        .await
        .expect("monthly hist");
    assert!((monthly_hist[0].points[0].value - 100.0).abs() < 1e-6);

    // Step 4: Prune 1mo with finite month_secs
    let policy_prune_month = RetentionPolicy {
        minute_secs: 0,
        hour_secs: 0,
        day_secs: 0,
        month_secs: Some(60),
    };
    let report4 = storage
        .compact_and_prune(mar_05, &policy_prune_month, 10_000_000)
        .await
        .expect("prune 1mo");
    assert_eq!(report4.pruned_samples, 3); // counter + gauge + hist at 1mo

    let after_prune = storage
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            feb_01,
            mar_05,
            Some(Resolution::Month),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("monthly after prune");
    assert!(after_prune.is_empty());
}

#[tokio::test]
async fn migrates_legacy_sqlite_database_missing_timeseries_tables() {
    let temp = TempDb::new("legacy-migration");

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(temp.path())
            .expect("private legacy sqlite file");
    }

    // Create a legacy 9-table database without ts_series, ts_samples, ts_batches.
    {
        let mut db = toasty::Db::builder()
            .max_pool_size(1)
            .build(toasty_driver_sqlite::Sqlite::open(temp.path()))
            .await
            .expect("open raw sqlite");

        let legacy_ddl = [
            "CREATE TABLE members (id TEXT PRIMARY KEY NOT NULL, clerk_subject TEXT NOT NULL, email TEXT NOT NULL, display_name TEXT NOT NULL, role TEXT NOT NULL, enabled BOOLEAN NOT NULL, trace_enabled BOOLEAN NOT NULL)",
            "CREATE TABLE tokens (id TEXT PRIMARY KEY NOT NULL, owner_id TEXT NOT NULL, name TEXT NOT NULL, hash TEXT NOT NULL, status TEXT NOT NULL, created_at_unix INTEGER NOT NULL, last_used_at_unix INTEGER, trace_enabled BOOLEAN NOT NULL)",
            "CREATE UNIQUE INDEX index_tokens_by_hash ON tokens (hash)",
            "CREATE TABLE private_policies (user_id TEXT PRIMARY KEY NOT NULL, policy TEXT NOT NULL)",
            "CREATE TABLE teams (id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, policy TEXT NOT NULL, created_at_unix INTEGER NOT NULL)",
            "CREATE UNIQUE INDEX index_teams_by_name ON teams (name)",
            "CREATE TABLE memberships (team_id TEXT NOT NULL, user_id TEXT NOT NULL, created_at_unix INTEGER NOT NULL, PRIMARY KEY (team_id, user_id))",
            "CREATE TABLE usage_records (id TEXT PRIMARY KEY NOT NULL, timestamp_unix_ms INTEGER NOT NULL, user_id TEXT NOT NULL, downstream_key_id TEXT NOT NULL, upstream_key_id TEXT NOT NULL, session_id TEXT NOT NULL, protocol TEXT NOT NULL, model TEXT, input_tokens INTEGER, output_tokens INTEGER, reasoning_tokens INTEGER, cache_read_tokens INTEGER, cache_write_tokens INTEGER, cost_micro_usd INTEGER, billing_source TEXT, allowance INTEGER, status TEXT NOT NULL, first_byte_ms INTEGER, total_ms INTEGER NOT NULL)",
            "CREATE TABLE upstream_keys (id TEXT PRIMARY KEY NOT NULL, secret TEXT NOT NULL, enabled BOOLEAN NOT NULL, free_models_enabled BOOLEAN NOT NULL, trace_enabled BOOLEAN NOT NULL, created_at_unix INTEGER NOT NULL, last_enabled_at_unix INTEGER NOT NULL, disable_cause TEXT)",
            "CREATE UNIQUE INDEX index_upstream_keys_by_secret ON upstream_keys (secret)",
            "CREATE TABLE usage_rollups (utc_day TEXT NOT NULL, user_id TEXT NOT NULL, downstream_key_id TEXT NOT NULL, provider TEXT NOT NULL, model TEXT NOT NULL, protocol TEXT NOT NULL, requests INTEGER NOT NULL, incomplete_requests INTEGER NOT NULL, failed_requests INTEGER NOT NULL, input_tokens INTEGER NOT NULL, output_tokens INTEGER NOT NULL, reasoning_tokens INTEGER NOT NULL, cache_read_tokens INTEGER NOT NULL, cache_write_tokens INTEGER NOT NULL, cost_micro_usd INTEGER NOT NULL, allowance INTEGER NOT NULL, first_byte_ms_sum INTEGER NOT NULL, first_byte_count INTEGER NOT NULL, total_ms_sum INTEGER NOT NULL, gen_ms_sum INTEGER NOT NULL, gen_output_tokens INTEGER NOT NULL, cost_known_requests INTEGER NOT NULL, PRIMARY KEY (utc_day, user_id, downstream_key_id, provider, model, protocol))",
            "CREATE TABLE usage_rollup_batches (batch_id TEXT PRIMARY KEY NOT NULL, delta_count INTEGER NOT NULL)",
        ];
        for sql in legacy_ddl {
            toasty::sql::query(sql)
                .exec(&mut db)
                .await
                .expect("create legacy table");
        }
    }

    let storage = SqlStorage::open(&temp.uri())
        .await
        .expect("migrates legacy db to include ts_* tables");
    assert!(
        storage
            .ingest_batch(
                "migrated-1",
                200,
                &[counter_pt(
                    "ocp_requests_total",
                    &[("provider", "p1")],
                    120,
                    3
                )],
            )
            .await
            .expect("ingest after migration")
    );

    // Reopen is idempotent and preserves ingested timeseries data.
    let reopened = SqlStorage::open(&temp.uri())
        .await
        .expect("reopen migrated");
    let streams = reopened
        .query_range(&query(
            "ocp_requests_total",
            vec![],
            0,
            300,
            Some(Resolution::Minute),
            vec!["provider"],
            Aggregation::Sum,
        ))
        .await
        .expect("query migrated");
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].points[0].value, 3.0);
}
