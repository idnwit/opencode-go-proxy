//! `TimeSeriesStore` integration tests: batch atomicity, queries, compaction, and pruning.

mod util;

use ocp_metrics_engine::{
    Aggregation, CompactionReport, DataPoint, GaugeAggregate, HistogramValue, IngestPoint, Label,
    LabelMatcher, LabelSet, MetricName, RangeQuery, Resolution, SampleValue, SeriesKey,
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
        vec!["model".into()],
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

    // Sum returns the observed total; Avg returns sum / count = 2000 / 10 = 200.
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
    assert_eq!(sum_streams[0].points[0].value, 2000.0);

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
    // t0 is aligned to every tier width (day/hour/30m/5m/minute all divide 86_400).
    let t0 = 86_400_u64;

    // Two minute buckets in batch-old (t0+60, t0+120), one later minute point in batch-open.
    let old_m1 = counter_pt("ocp_requests_total", &[("model", "m1")], t0 + 60, 4);
    let old_m2 = counter_pt("ocp_requests_total", &[("model", "m1")], t0 + 120, 6);
    let open_m = counter_pt("ocp_requests_total", &[("model", "m1")], t0 + 1_560, 2);

    assert_eq!(
        block_on(storage.ingest_batch("batch-old", t0 + 130, &[old_m1, old_m2])),
        Ok(true)
    );
    assert_eq!(
        block_on(storage.ingest_batch("batch-open", t0 + 1_560, &[open_m])),
        Ok(true)
    );

    // Compact at t0+1590 with batch_ttl_s=100:
    // - minute cutoff = align(t0+1590) - 14*60 = t0+720, so minute buckets +60/+120
    //   roll up into the 5m bucket at t0 (value 10); the bucket at +1560 stays.
    // - batch-old (ingested t0+130 <= t0+1490) is pruned; batch-open (t0+1560) is kept.
    let report = block_on(storage.compact_and_prune(t0 + 1_590, 100)).expect("compaction");
    assert_eq!(
        report,
        CompactionReport {
            rolled_up: 2,
            pruned_samples: 2,
            pruned_batches: 1,
        }
    );

    let metric = MetricName::new("ocp_requests_total").expect("metric");
    let five_min_streams = block_on(
        storage.query_range(
            &RangeQuery::new(
                metric.clone(),
                Vec::new(),
                t0,
                t0 + 3_600,
                Some(Resolution::FiveMinutes),
                Vec::new(),
                Aggregation::Sum,
            )
            .expect("q"),
        ),
    )
    .expect("5m query");
    assert_eq!(
        five_min_streams[0].points,
        vec![DataPoint {
            timestamp_unix_s: t0,
            value: 10.0,
        }]
    );

    let min_streams = block_on(
        storage.query_range(
            &RangeQuery::new(
                metric.clone(),
                Vec::new(),
                t0,
                t0 + 3_600,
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
            timestamp_unix_s: t0 + 1_560,
            value: 2.0,
        }]
    );

    // Re-ingesting the evicted batch_id ("batch-old") succeeds again; "batch-open" is still deduped.
    let replay_old = counter_pt("ocp_requests_total", &[("model", "m1")], t0 + 1_570, 5);
    assert_eq!(
        block_on(storage.ingest_batch("batch-old", t0 + 1_570, &[replay_old])),
        Ok(true)
    );
    let replay_open = counter_pt("ocp_requests_total", &[("model", "m1")], t0 + 1_575, 99);
    assert_eq!(
        block_on(storage.ingest_batch("batch-open", t0 + 1_580, &[replay_open])),
        Ok(false)
    );

    // Advance 31 days: every rolling tier window is exceeded, so all data
    // cascades 1m -> 5m -> 30m -> 1h -> 1d inside one pass.
    // minute: bucket t0+1560 (2+5=7) -> 5m bucket t0+1500: +1.
    // 5m: buckets t0 (10) and t0+1500 (7) -> 30m bucket t0 (17): +2.
    // 30m: bucket t0 (17) -> 1h bucket t0: +1.
    // 1h: bucket t0 (17) -> 1d bucket t0: +1.
    // Both batches are far beyond the 7d ttl: pruned_batches = 2.
    let now2 = t0 + 1_590 + 31 * 86_400;
    let cascade = block_on(storage.compact_and_prune(now2, 7 * 86_400)).expect("cascade");
    assert_eq!(
        cascade,
        CompactionReport {
            rolled_up: 5,
            pruned_samples: 5,
            pruned_batches: 2,
        }
    );

    let day_streams = block_on(
        storage.query_range(
            &RangeQuery::new(
                metric.clone(),
                Vec::new(),
                t0,
                now2,
                Some(Resolution::Day),
                Vec::new(),
                Aggregation::Sum,
            )
            .expect("q"),
        ),
    )
    .expect("day query");
    assert_eq!(
        day_streams[0].points,
        vec![DataPoint {
            timestamp_unix_s: t0,
            value: 17.0,
        }]
    );

    // The fixed tiers are empty and the day tier accumulates without pruning:
    // a repeated pass at the same time is a no-op.
    for resolution in [
        Resolution::Minute,
        Resolution::FiveMinutes,
        Resolution::ThirtyMinutes,
        Resolution::Hour,
    ] {
        let empty = block_on(
            storage.query_range(
                &RangeQuery::new(
                    metric.clone(),
                    Vec::new(),
                    t0,
                    now2,
                    Some(resolution),
                    Vec::new(),
                    Aggregation::Sum,
                )
                .expect("q"),
            ),
        )
        .expect("empty query");
        assert!(
            empty.is_empty(),
            "tier {} must be empty",
            resolution.as_str()
        );
    }
    let noop = block_on(storage.compact_and_prune(now2, 7 * 86_400)).expect("noop pass");
    assert_eq!(noop, CompactionReport::default());
}
