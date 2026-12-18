//! `TimeSeriesStore` integration tests: batch atomicity, queries, compaction, and pruning.

mod util;

use ocp_kernel_timeseries::{
    Aggregation, CompactionReport, DataPoint, GaugeAggregate, HistogramValue, IngestPoint, Label,
    LabelMatcher, LabelSet, MetricName, RangeQuery, Resolution, RetentionPolicy, SampleValue,
    SeriesKey,
};
use ocp_storage_contract::{StorageError, TimeSeriesStore};
use ocp_storage_inmem::InMemoryStorage;
use util::block_on;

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

fn counter_pt(metric: &str, pairs: &[(&str, &str)], ts: u64, value: u64) -> IngestPoint {
    IngestPoint {
        series: series(metric, pairs),
        timestamp_unix_s: ts,
        value: SampleValue::Counter(value),
    }
}

fn gauge_pt(metric: &str, pairs: &[(&str, &str)], ts: u64, value: f64) -> IngestPoint {
    IngestPoint {
        series: series(metric, pairs),
        timestamp_unix_s: ts,
        value: SampleValue::Gauge(GaugeAggregate::single(value, ts)),
    }
}

fn hist_pt(
    metric: &str,
    pairs: &[(&str, &str)],
    ts: u64,
    bounds_ms: Vec<u64>,
    counts: Vec<u64>,
    sum: u64,
    count: u64,
) -> IngestPoint {
    IngestPoint {
        series: series(metric, pairs),
        timestamp_unix_s: ts,
        value: SampleValue::Histogram(
            HistogramValue::new(bounds_ms, counts, sum, count).expect("valid histogram"),
        ),
    }
}

#[test]
fn ingest_batch_is_idempotent_and_aligns_to_minute_buckets() {
    let storage = InMemoryStorage::new();
    let p1 = counter_pt("ocp_requests_total", &[("model", "alpha")], 65, 3);
    let p2 = counter_pt("ocp_requests_total", &[("model", "alpha")], 119, 7);

    assert_eq!(
        block_on(storage.ingest_batch("b1", 120, &[p1.clone(), p2.clone()])),
        Ok(true)
    );
    // Replaying the same batch_id is a no-op and returns Ok(false).
    assert_eq!(
        block_on(storage.ingest_batch("b1", 125, &[p1, p2])),
        Ok(false)
    );

    let query = RangeQuery::new(
        MetricName::new("ocp_requests_total").expect("metric"),
        Vec::new(),
        0,
        300,
        Some(Resolution::Minute),
        Vec::new(),
        Aggregation::Sum,
    )
    .expect("valid query");

    let streams = block_on(storage.query_range(&query)).expect("query succeeds");
    assert_eq!(streams.len(), 1);
    assert_eq!(
        streams[0].points,
        vec![DataPoint {
            timestamp_unix_s: 60,
            value: 10.0,
        }]
    );
}

#[test]
fn ingest_batch_fails_atomically_on_incompatible_merge() {
    let storage = InMemoryStorage::new();
    let existing = counter_pt("ocp_requests_total", &[("model", "alpha")], 60, 5);
    assert_eq!(
        block_on(storage.ingest_batch("seed", 60, &[existing])),
        Ok(true)
    );

    // First point in "bad-batch" is a valid new series; second point conflicts with existing counter.
    let valid_new = counter_pt("ocp_requests_total", &[("model", "beta")], 60, 9);
    let conflicting = gauge_pt("ocp_requests_total", &[("model", "alpha")], 90, 2.0);
    assert_eq!(
        block_on(storage.ingest_batch("bad-batch", 100, &[valid_new.clone(), conflicting])),
        Err(StorageError::InvalidInput)
    );

    // Also test intra-batch histogram bound mismatch atomicity.
    let h1 = hist_pt(
        "ocp_ttft_ms",
        &[("model", "alpha")],
        120,
        vec![100, 500],
        vec![1, 0, 0],
        50,
        1,
    );
    let h2_bad = hist_pt(
        "ocp_ttft_ms",
        &[("model", "alpha")],
        130,
        vec![100, 600],
        vec![0, 1, 0],
        200,
        1,
    );
    assert_eq!(
        block_on(storage.ingest_batch("bad-hist", 140, &[valid_new.clone(), h1, h2_bad])),
        Err(StorageError::InvalidInput)
    );

    // Neither "beta" nor "ocp_ttft_ms" should have been persisted.
    let q_req = RangeQuery::new(
        MetricName::new("ocp_requests_total").expect("metric"),
        Vec::new(),
        0,
        300,
        Some(Resolution::Minute),
        Vec::new(),
        Aggregation::Sum,
    )
    .expect("valid query");
    let streams = block_on(storage.query_range(&q_req)).expect("query");
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].labels.get("model"), Some("alpha"));
    assert_eq!(streams[0].points[0].value, 5.0);

    // Because "bad-batch" failed atomically, its batch_id was not recorded and can be retried cleanly.
    assert_eq!(
        block_on(storage.ingest_batch("bad-batch", 150, &[valid_new])),
        Ok(true)
    );
}

#[test]
fn query_filters_groups_and_aggregates_counters_and_gauges() {
    let storage = InMemoryStorage::new();
    let points = vec![
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p1"), ("model", "m1")],
            60,
            120,
        ),
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p1"), ("model", "m2")],
            70,
            180,
        ),
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p2"), ("model", "m1")],
            80,
            600,
        ),
        counter_pt(
            "ocp_tokens_total",
            &[("provider", "p1"), ("model", "m1")],
            120,
            240,
        ),
        gauge_pt(
            "ocp_upstream_pool_keys",
            &[("provider", "p1"), ("state", "ready")],
            60,
            4.0,
        ),
        gauge_pt(
            "ocp_upstream_pool_keys",
            &[("provider", "p1"), ("state", "ready")],
            75,
            10.0,
        ),
        gauge_pt(
            "ocp_upstream_pool_keys",
            &[("provider", "p2"), ("state", "ready")],
            80,
            2.0,
        ),
    ];
    assert_eq!(block_on(storage.ingest_batch("b1", 130, &points)), Ok(true));

    let tokens_metric = MetricName::new("ocp_tokens_total").expect("metric");
    let cases = [
        (
            "sum_eq_provider_group_by_provider",
            vec![LabelMatcher::Eq("provider".into(), "p1".into())],
            vec!["provider".into()],
            Aggregation::Sum,
            vec![(60, 300.0), (120, 240.0)],
        ),
        (
            "avg_in_model_group_by_provider",
            vec![LabelMatcher::In(
                "model".into(),
                vec!["m1".into(), "m2".into()],
            )],
            vec!["provider".into()],
            Aggregation::Avg,
            // p1 has 2 series at ts=60 (120, 180 -> avg 150) and 1 at ts=120 (240).
            vec![(60, 150.0), (120, 240.0)],
        ),
        (
            "rate_eq_provider",
            vec![LabelMatcher::Eq("provider".into(), "p1".into())],
            vec!["provider".into()],
            Aggregation::Rate,
            // 300 / 60s = 5.0/s, 240 / 60s = 4.0/s
            vec![(60, 5.0), (120, 4.0)],
        ),
    ];
    for (name, matchers, group_by, agg, expected) in cases {
        let query = RangeQuery::new(
            tokens_metric.clone(),
            matchers,
            60,
            180,
            None, // auto_resolution(120s) -> Minute
            group_by,
            agg,
        )
        .expect("query");
        let streams = block_on(storage.query_range(&query)).expect("query succeeds");
        let p1 = streams
            .iter()
            .find(|s| s.labels.get("provider") == Some("p1"))
            .expect("p1 stream present");
        let got: Vec<(u64, f64)> = p1
            .points
            .iter()
            .map(|p| (p.timestamp_unix_s, p.value))
            .collect();
        assert_eq!(got, expected, "case={name}");
    }

    // Gauge Min, Max, and Avg (weighted by observation count).
    let gauge_metric = MetricName::new("ocp_upstream_pool_keys").expect("metric");
    for (agg, want) in [
        (Aggregation::Min, 2.0),
        (Aggregation::Max, 10.0),
        // p1 has {count: 2, sum: 14.0}, p2 has {count: 1, sum: 2.0} -> 16.0 / 3
        (Aggregation::Avg, 16.0 / 3.0),
    ] {
        let query = RangeQuery::new(
            gauge_metric.clone(),
            vec![LabelMatcher::Eq("state".into(), "ready".into())],
            60,
            120,
            Some(Resolution::Minute),
            vec!["state".into()],
            agg,
        )
        .expect("query");
        let streams = block_on(storage.query_range(&query)).expect("query");
        assert_eq!(streams.len(), 1);
        assert_eq!(streams[0].points.len(), 1);
        assert!((streams[0].points[0].value - want).abs() < 1e-9);
    }
}

#[test]
fn query_aggregates_histograms_and_computes_quantiles() {
    let storage = InMemoryStorage::new();
    let points = vec![
        hist_pt(
            "ocp_ttft_ms",
            &[("provider", "p1"), ("model", "m1")],
            60,
            vec![100, 500],
            vec![4, 1, 0],
            600,
            5,
        ),
        hist_pt(
            "ocp_ttft_ms",
            &[("provider", "p1"), ("model", "m2")],
            60,
            vec![100, 500],
            vec![1, 4, 0],
            1_400,
            5,
        ),
        // Empty histogram at ts=120 should be skipped by Quantile (None).
        hist_pt(
            "ocp_ttft_ms",
            &[("provider", "p1"), ("model", "m1")],
            120,
            vec![100, 500],
            vec![0, 0, 0],
            0,
            0,
        ),
    ];
    assert_eq!(block_on(storage.ingest_batch("h1", 150, &points)), Ok(true));

    let metric = MetricName::new("ocp_ttft_ms").expect("metric");
    let q_p50 = RangeQuery::new(
        metric.clone(),
        Vec::new(),
        60,
        180,
        Some(Resolution::Minute),
        vec!["provider".into()],
        Aggregation::Quantile(0.5),
    )
    .expect("query");
    let streams = block_on(storage.query_range(&q_p50)).expect("p50");
    assert_eq!(streams.len(), 1);
    assert_eq!(streams[0].points.len(), 1);
    assert!((streams[0].points[0].value - 100.0).abs() < 1e-6);

    let q_p95 = RangeQuery::new(
        metric.clone(),
        Vec::new(),
        60,
        180,
        Some(Resolution::Minute),
        vec!["provider".into()],
        Aggregation::Quantile(0.95),
    )
    .expect("query");
    let streams = block_on(storage.query_range(&q_p95)).expect("p95");
    assert!((streams[0].points[0].value - 460.0).abs() < 1e-6);

    // Sum returns total observation count; Avg returns sum / count = 2000 / 10 = 200.
    let q_sum = RangeQuery::new(
        metric.clone(),
        Vec::new(),
        60,
        120,
        Some(Resolution::Minute),
        vec!["provider".into()],
        Aggregation::Sum,
    )
    .expect("query");
    let sum_streams = block_on(storage.query_range(&q_sum)).expect("sum");
    assert_eq!(sum_streams[0].points[0].value, 10.0);

    let q_avg = RangeQuery::new(
        metric.clone(),
        Vec::new(),
        60,
        120,
        Some(Resolution::Minute),
        vec!["provider".into()],
        Aggregation::Avg,
    )
    .expect("query");
    let avg_streams = block_on(storage.query_range(&q_avg)).expect("avg");
    assert!((avg_streams[0].points[0].value - 200.0).abs() < 1e-6);

    // Cross-series incompatible histogram bounds in Quantile fails cleanly.
    let mismatched = hist_pt(
        "ocp_ttft_ms",
        &[("provider", "p1"), ("model", "m3")],
        60,
        vec![100, 700],
        vec![1, 1, 0],
        300,
        2,
    );
    assert_eq!(
        block_on(storage.ingest_batch("h2", 160, &[mismatched])),
        Ok(true)
    );
    assert_eq!(
        block_on(storage.query_range(&q_p50)),
        Err(StorageError::InvalidInput)
    );

    // Directly constructed invalid RangeQuery is rejected without panicking.
    let invalid_range = RangeQuery {
        metric,
        matchers: Vec::new(),
        from_unix_s: 200,
        to_unix_s: 100,
        resolution: None,
        group_by: Vec::new(),
        aggregation: Aggregation::Sum,
    };
    assert_eq!(
        block_on(storage.query_range(&invalid_range)),
        Err(StorageError::InvalidInput)
    );
}

#[test]
fn compacts_across_resolutions_prunes_expired_buckets_and_evicts_batches() {
    let storage = InMemoryStorage::new();
    // 2024-01-15T00:00:00Z = 1_705_276_800
    // 2024-01-01T00:00:00Z = 1_704_067_200
    let jan15_00_00 = 1_705_276_800_u64;
    let jan01_month = 1_704_067_200_u64;

    // Two closed minute buckets inside the same hour, plus one open minute bucket at `now`.
    let old_m1 = counter_pt(
        "ocp_requests_total",
        &[("model", "m1")],
        jan15_00_00 + 60,
        4,
    );
    let old_m2 = counter_pt(
        "ocp_requests_total",
        &[("model", "m1")],
        jan15_00_00 + 120,
        6,
    );
    // Open bucket at t = jan15_00_00 + 180 when now = jan15_00_00 + 195.
    let open_m = counter_pt(
        "ocp_requests_total",
        &[("model", "m1")],
        jan15_00_00 + 195,
        2,
    );

    assert_eq!(
        block_on(storage.ingest_batch("batch-old", jan15_00_00 + 130, &[old_m1, old_m2])),
        Ok(true)
    );
    assert_eq!(
        block_on(storage.ingest_batch("batch-open", jan15_00_00 + 195, &[open_m])),
        Ok(true)
    );

    // Compact with minute_secs=0 at now = jan15_00_00 + 195, batch_ttl_s=30:
    // - old_m1 (60) and old_m2 (120) roll up into Hour(jan15_00_00) = 10.
    // - open_m (180) stays in Minute because its bucket is still open at 195.
    // - batch-old (ingested 130 <= 195 - 30) is pruned; batch-open (195) is retained.
    let policy_min_only = RetentionPolicy {
        minute_secs: 0,
        hour_secs: 365 * 86_400,
        day_secs: 730 * 86_400,
        month_secs: None,
    };
    let report = block_on(storage.compact_and_prune(jan15_00_00 + 195, &policy_min_only, 30))
        .expect("compaction");
    assert_eq!(
        report,
        CompactionReport {
            rolled_up: 2,
            pruned_samples: 2,
            pruned_batches: 1,
        }
    );

    let metric = MetricName::new("ocp_requests_total").expect("metric");
    let hour_streams = block_on(
        storage.query_range(
            &RangeQuery::new(
                metric.clone(),
                Vec::new(),
                jan15_00_00,
                jan15_00_00 + 3_600,
                Some(Resolution::Hour),
                Vec::new(),
                Aggregation::Sum,
            )
            .expect("q"),
        ),
    )
    .expect("hour query");
    assert_eq!(
        hour_streams[0].points,
        vec![DataPoint {
            timestamp_unix_s: jan15_00_00,
            value: 10.0,
        }]
    );

    let min_streams = block_on(
        storage.query_range(
            &RangeQuery::new(
                metric.clone(),
                Vec::new(),
                jan15_00_00,
                jan15_00_00 + 3_600,
                Some(Resolution::Minute),
                Vec::new(),
                Aggregation::Sum,
            )
            .expect("q"),
        ),
    )
    .expect("minute query");
    assert_eq!(
        min_streams[0].points,
        vec![DataPoint {
            timestamp_unix_s: jan15_00_00 + 180,
            value: 2.0,
        }]
    );

    // Re-ingesting the evicted batch_id ("batch-old") succeeds again; "batch-open" is still deduped.
    let replay_open = counter_pt(
        "ocp_requests_total",
        &[("model", "m1")],
        jan15_00_00 + 195,
        99,
    );
    assert_eq!(
        block_on(storage.ingest_batch("batch-open", jan15_00_00 + 196, &[replay_open])),
        Ok(false)
    );
    let replay_old = counter_pt(
        "ocp_requests_total",
        &[("model", "m1")],
        jan15_00_00 + 60,
        5,
    );
    assert_eq!(
        block_on(storage.ingest_batch("batch-old", jan15_00_00 + 200, &[replay_old])),
        Ok(true)
    );

    // Advance well past default 730d retention so remaining Minute -> Hour -> Day -> Month all cascade.
    // 2027-01-01T00:00:00Z = 1_798_761_600
    let year_2027 = 1_798_761_600_u64;
    let default_policy = RetentionPolicy::default();
    let cascade_report =
        block_on(storage.compact_and_prune(year_2027, &default_policy, 7 * 86_400))
            .expect("cascade");
    // Minute had 2 buckets (60 and 180) -> rolled to Hour(jan15_00_00): +2.
    // Hour(jan15_00_00) now has 10 + 5 + 2 = 17 -> rolled to Day(jan15_00_00): +1.
    // Day(jan15_00_00) -> rolled to Month(jan01_month): +1.
    // Batches "batch-open" and "batch-old" both expired: pruned_batches = 2.
    assert_eq!(
        cascade_report,
        CompactionReport {
            rolled_up: 4,
            pruned_samples: 4,
            pruned_batches: 2,
        }
    );

    let month_streams = block_on(
        storage.query_range(
            &RangeQuery::new(
                metric.clone(),
                Vec::new(),
                jan01_month,
                year_2027,
                Some(Resolution::Month),
                Vec::new(),
                Aggregation::Sum,
            )
            .expect("q"),
        ),
    )
    .expect("month query");
    assert_eq!(
        month_streams[0].points,
        vec![DataPoint {
            timestamp_unix_s: jan01_month,
            value: 17.0,
        }]
    );

    // Now prune Month buckets with finite month_secs TTL.
    let prune_month_policy = RetentionPolicy {
        month_secs: Some(365 * 86_400),
        ..RetentionPolicy::default()
    };
    let month_prune =
        block_on(storage.compact_and_prune(year_2027, &prune_month_policy, 7 * 86_400))
            .expect("month prune");
    assert_eq!(
        month_prune,
        CompactionReport {
            rolled_up: 0,
            pruned_samples: 1,
            pruned_batches: 0,
        }
    );
    let empty = block_on(
        storage.query_range(
            &RangeQuery::new(
                metric,
                Vec::new(),
                jan01_month,
                year_2027,
                Some(Resolution::Month),
                Vec::new(),
                Aggregation::Sum,
            )
            .expect("q"),
        ),
    )
    .expect("empty month query");
    assert!(empty.is_empty());
}
