//! Derivation-math and assembly tests for the pool-key usage detail.

use ocp_kernel_accounts::{Role, UserId};
use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, UnixSeconds, UpstreamMeters,
};
use ocp_metrics_engine::{
    HistogramValue, IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey,
};
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, TimeSeriesStore, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;

use crate::pool::NullPoolRuntime;
use crate::pool_key_math::{median, ratio, share_percent};
use crate::{ConsoleError, ConsoleIdentity, Period};

const NOW: UnixSeconds = 1_708_099_200; // 2024-02-15T12:00:00Z
const KEY: &str = "ocuk_testkey1";
const SECRET: &str = "oc_sk_9f2abcdef1x7yzaa";

fn admin() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("admin-1"), Role::Admin, "sess".to_owned())
}

fn member() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "sess".to_owned())
}

fn series(metric: &str, labels: &[(&str, &str)]) -> SeriesKey {
    let labels: Vec<Label> = labels
        .iter()
        .map(|(k, v)| Label::new(*k, *v).expect("label"))
        .collect();
    SeriesKey::new(
        MetricName::new(metric).expect("metric"),
        LabelSet::new(labels).expect("label set"),
    )
}

fn counter(series: SeriesKey, ts: u64, value: u64) -> IngestPoint {
    IngestPoint {
        series,
        timestamp_unix_s: ts,
        value: SampleValue::Counter(value),
    }
}

fn gauge(series: SeriesKey, ts: u64, value: f64) -> IngestPoint {
    IngestPoint {
        series,
        timestamp_unix_s: ts,
        value: SampleValue::Gauge(ocp_metrics_engine::GaugeAggregate::single(value, ts)),
    }
}

fn histogram(series: SeriesKey, ts: u64, counts: &[u64], sum: u64) -> IngestPoint {
    let hist = HistogramValue::new(
        vec![100, 500, 1_000, 5_000],
        counts.to_vec(),
        sum,
        counts.iter().sum(),
    )
    .expect("histogram");
    IngestPoint {
        series,
        timestamp_unix_s: ts,
        value: SampleValue::Histogram(hist),
    }
}

fn at_hour(hour: u64) -> u64 {
    NOW - hour * 3_600
}

/// Seeds one key plus ops metrics: key `ocuk_testkey1` carries 100 requests
/// (80 kimi-k3, 20 glm-5.3), 10 errors (6 rate_limited, 4 upstream_5xx), 3
/// failovers, ttft histograms, and quota gauges; a second key carries 100
/// requests and 0 errors so fleet totals are 200.
async fn seeded_storage() -> InMemoryStorage {
    let storage = InMemoryStorage::new();
    let record = StoredUpstreamKey::new(
        KeyId::new(KEY),
        UpstreamKeySecret::new(SECRET.to_owned()),
        true,
        NOW - 86_400,
    );
    storage
        .upsert_upstream_key(&record)
        .await
        .expect("seed key");

    let mut points = Vec::new();
    for (model, value) in [("kimi-k3", 80u64), ("glm-5.3", 20u64)] {
        points.push(counter(
            series(
                "ocp_upstream_requests_total",
                &[
                    ("upstream_key_id", KEY),
                    ("provider", "opencode-go"),
                    ("model", model),
                    ("status", "completed"),
                ],
            ),
            at_hour(2),
            value,
        ));
    }
    // Fleet second key: 100 requests, no errors.
    points.push(counter(
        series(
            "ocp_upstream_requests_total",
            &[
                ("upstream_key_id", "ocuk_other99"),
                ("provider", "opencode-go"),
                ("model", "kimi-k3"),
                ("status", "completed"),
            ],
        ),
        at_hour(2),
        100,
    ));
    for (class, value) in [("rate_limited", 6u64), ("upstream_5xx", 4u64)] {
        points.push(counter(
            series(
                "ocp_upstream_errors_total",
                &[
                    ("upstream_key_id", KEY),
                    ("provider", "opencode-go"),
                    ("error_class", class),
                ],
            ),
            at_hour(2),
            value,
        ));
    }
    points.push(counter(
        series(
            "ocp_upstream_5xx_errors_total",
            &[
                ("upstream_key_id", KEY),
                ("provider", "opencode-go"),
                ("model", "kimi-k3"),
            ],
        ),
        at_hour(2),
        4,
    ));
    points.push(counter(
        series(
            "ocp_failover_events_total",
            &[
                ("upstream_key_id", KEY),
                ("provider", "opencode-go"),
                ("reason", "rate_limited"),
            ],
        ),
        at_hour(2),
        3,
    ));
    // TTFT histograms: key observes mostly low latencies; the other key's
    // observations shift the pooled distribution upward.
    points.push(histogram(
        series(
            "ocp_ttft_ms",
            &[
                ("provider", "opencode-go"),
                ("model", "kimi-k3"),
                ("upstream_key_id", KEY),
            ],
        ),
        at_hour(2),
        &[8, 2, 0, 0, 0],
        1_000,
    ));
    points.push(histogram(
        series(
            "ocp_ttft_ms",
            &[
                ("provider", "opencode-go"),
                ("model", "kimi-k3"),
                ("upstream_key_id", "ocuk_other99"),
            ],
        ),
        at_hour(2),
        &[0, 0, 8, 2, 0],
        8_000,
    ));
    points.push(gauge(
        series(
            "ocp_upstream_quota_remaining",
            &[
                ("upstream_key_id", KEY),
                ("provider", "opencode-go"),
                ("window", "rolling"),
            ],
        ),
        at_hour(1),
        0.42,
    ));
    storage
        .ingest_batch("b1", NOW, &points)
        .await
        .expect("ingest");
    // Production queries read compacted coarser resolutions (24h -> 30m
    // buckets): the background compaction loop runs every 5 minutes, so the
    // test compacts the same way rather than querying raw 1m buckets.
    storage
        .compact_and_prune(NOW, 7 * 86_400)
        .await
        .expect("compact");
    storage
}

async fn assemble_on(
    storage: &InMemoryStorage,
    model: Option<String>,
) -> crate::pool_key_usage::PoolKeyUsageView {
    let request = crate::pool_key_usage::PoolKeyUsageRequest {
        key: KeyId::new(KEY),
        period: Period::Hours24,
        model,
        supports_balance: false,
    };
    crate::pool_key_usage::assemble(
        storage,
        storage,
        &NullPoolRuntime,
        &crate::NullLiveRequestLog,
        &admin(),
        &request,
        NOW,
    )
    .await
    .expect("assemble")
}

#[test]
fn derivation_primitives_are_exact() {
    assert_eq!(ratio(1.0, 4.0), Some(0.25));
    assert_eq!(ratio(1.0, 0.0), None, "case=zero denominator");
    assert_eq!(median(&[0.1, 0.5, 0.2]), Some(0.2), "case=odd median");
    assert_eq!(median(&[0.1, 0.3]), Some(0.2), "case=even median");
    assert_eq!(median(&[]), None, "case=empty median");
    assert_eq!(share_percent(50.0, 200.0), Some(25));
    assert_eq!(share_percent(1.0, 0.0), None, "case=zero total");
}

#[tokio::test]
async fn derives_kpis_breakdown_and_quality_from_ops_metrics() {
    let storage = seeded_storage().await;
    let view = assemble_on(&storage, None).await;

    assert!(view.has_ops_data, "case=ops data detected");
    assert_eq!(view.masked, "oc_sk_9f2a…yzaa", "case=masked form");
    assert_eq!(view.provider.as_deref(), Some("opencode-go"));

    // KPI derivations: ratios of counters at query time.
    assert_eq!(view.kpis.requests, 100, "case=key requests");
    assert_eq!(view.kpis.error_rate, Some(0.1), "case=10/100 error rate");
    assert_eq!(
        view.kpis.pool_median_error_rate,
        Some(0.05),
        "case=median of per-key rates [0.1, 0.0]"
    );
    assert_eq!(view.kpis.rate_limit_incidents, 6, "case=429 incidents");
    assert_eq!(view.kpis.failovers, 3, "case=failovers");
    assert_eq!(
        view.kpis.traffic_share_percent,
        Some(50),
        "case=100 of 200 fleet requests"
    );

    // Model breakdown ranked by requests.
    assert_eq!(view.model_rows.len(), 2, "case=two models");
    assert_eq!(view.model_rows[0].model, "kimi-k3");
    assert_eq!(view.model_rows[0].requests, 80);
    assert_eq!(view.model_rows[0].share_percent, 80);
    assert_eq!(view.model_rows[0].upstream_5xx, 4, "case=per-model 5xx");
    assert_eq!(view.models_present, vec!["glm-5.3", "kimi-k3"]);

    // Traffic chart is per-model aligned.
    assert!(!view.traffic.series.is_empty(), "case=traffic series");
    assert!(
        !view.errors_by_class.series.is_empty(),
        "case=error classes"
    );

    // TTFT quantiles: key p50 lands in the 0..100 bucket region, the pooled
    // reference (histograms merged across keys) sits far higher.
    let key_p50 = view
        .ttft
        .series
        .iter()
        .find(|(name, _)| name == "key p50")
        .and_then(|(_, values)| values.iter().flatten().next().copied());
    let pool_p50 = view
        .ttft
        .series
        .iter()
        .find(|(name, _)| name == "pool p50")
        .and_then(|(_, values)| values.iter().flatten().next().copied());
    assert!(key_p50.expect("key p50") < 500.0, "case=key p50 low");
    assert!(pool_p50.expect("pool p50") >= 500.0, "case=pooled p50 high");

    // Quota windows render the latest gauge level.
    assert_eq!(view.quota_windows, vec![("rolling".to_owned(), 0.42)]);
}

#[tokio::test]
async fn model_filter_scopes_traffic_but_not_error_classes() {
    let storage = seeded_storage().await;
    let view = assemble_on(&storage, Some("glm-5.3".to_owned())).await;
    assert_eq!(view.kpis.requests, 20, "case=filtered traffic");
    assert_eq!(view.model_rows.len(), 1, "case=one breakdown row");
    // Errors are key-level: the filter must not silently rescale them.
    assert_eq!(view.kpis.rate_limit_incidents, 6, "case=key-level errors");
    // Out-of-catalog filters clamp to no filter.
    let clamped = assemble_on(&storage, Some("not-a-model".to_owned())).await;
    assert_eq!(clamped.model_filter, None, "case=clamped");
    assert_eq!(clamped.kpis.requests, 100, "case=clamped totals");
}

#[tokio::test]
async fn empty_ops_data_and_unknown_keys_are_honest() {
    let storage = InMemoryStorage::new();
    let record = StoredUpstreamKey::new(
        KeyId::new(KEY),
        UpstreamKeySecret::new(SECRET.to_owned()),
        true,
        NOW - 86_400,
    );
    storage
        .upsert_upstream_key(&record)
        .await
        .expect("seed key");
    let view = assemble_on(&storage, None).await;
    assert!(!view.has_ops_data, "case=no ops data");
    assert_eq!(view.kpis.requests, 0);
    assert_eq!(view.kpis.error_rate, None, "case=no fabricated rate");
    assert!(view.ttft.series.is_empty(), "case=no ttft series");

    let missing_request = crate::pool_key_usage::PoolKeyUsageRequest {
        key: KeyId::new("ocuk_missing"),
        period: Period::Hours24,
        model: None,
        supports_balance: false,
    };
    let missing = crate::pool_key_usage::assemble(
        &storage,
        &storage,
        &NullPoolRuntime,
        &crate::NullLiveRequestLog,
        &admin(),
        &missing_request,
        NOW,
    )
    .await;
    assert_eq!(
        missing.err(),
        Some(ConsoleError::NotFound),
        "case=unknown key"
    );

    let forbidden_request = crate::pool_key_usage::PoolKeyUsageRequest {
        key: KeyId::new(KEY),
        period: Period::Hours24,
        model: None,
        supports_balance: false,
    };
    let forbidden = crate::pool_key_usage::assemble(
        &storage,
        &storage,
        &NullPoolRuntime,
        &crate::NullLiveRequestLog,
        &member(),
        &forbidden_request,
        NOW,
    )
    .await;
    assert_eq!(
        forbidden.err(),
        Some(ConsoleError::Forbidden),
        "case=member"
    );
}

#[tokio::test]
async fn multi_day_spans_cover_the_cascading_resolution_ladder_hole() {
    // The ladder hole is a cascading chain: 5m-old data lives only in the
    // 1m tier, 30m-old in the 5m tier, 3h-old in the 30m tier, 2d-old in the
    // 1h tier. A 7d-span union query must surface ALL of them exactly once.
    let storage = InMemoryStorage::new();
    let record = StoredUpstreamKey::new(
        KeyId::new(KEY),
        UpstreamKeySecret::new(SECRET.to_owned()),
        true,
        NOW - 40 * 86_400,
    );
    storage
        .upsert_upstream_key(&record)
        .await
        .expect("seed key");
    let mk = |age_secs: u64, value: u64| {
        counter(
            series(
                "ocp_upstream_requests_total",
                &[
                    ("upstream_key_id", KEY),
                    ("provider", "opencode-go"),
                    ("model", "kimi-k3"),
                    ("status", "completed"),
                ],
            ),
            NOW - age_secs,
            value,
        )
    };
    // Distinct powers of two per tier: the sum proves every tier contributed
    // exactly once (1 + 2 + 4 + 8 = 15).
    let points = vec![
        mk(5 * 60, 1),     // 1m tier
        mk(30 * 60, 2),    // 5m tier
        mk(3 * 3_600, 4),  // 30m tier
        mk(2 * 86_400, 8), // 1h tier
    ];
    storage
        .ingest_batch("b1", NOW, &points)
        .await
        .expect("ingest");
    storage
        .compact_and_prune(NOW, 7 * 86_400)
        .await
        .expect("compact");

    let request = crate::pool_key_usage::PoolKeyUsageRequest {
        key: KeyId::new(KEY),
        period: Period::Days7,
        model: None,
        supports_balance: false,
    };
    let view = crate::pool_key_usage::assemble(
        &storage,
        &storage,
        &NullPoolRuntime,
        &crate::NullLiveRequestLog,
        &admin(),
        &request,
        NOW,
    )
    .await
    .expect("assemble");
    assert_eq!(
        view.kpis.requests, 15,
        "case=every cascading tier contributes exactly once"
    );
    // The 2d-old point lands in an older 1h-grid bucket than the three
    // recent points, so the merged chart carries at least two buckets.
    let buckets = view.traffic.timestamps_unix.len();
    assert!(buckets >= 2, "case=distinct age buckets present: {buckets}");
    // Grid alignment: every chart timestamp is a whole 1h bucket start.
    assert!(
        view.traffic
            .timestamps_unix
            .iter()
            .all(|ts| ts % 3_600 == 0),
        "case=regridded onto the 1h auto grid"
    );
}

#[test]
fn request_filters_match_upstream_key_additively() {
    let entry = crate::LiveRequest {
        id: "r1".to_owned(),
        timestamp_unix_ms: 1_000,
        user_id: UserId::new("u1"),
        downstream_key_id: ocp_kernel_accounts::DownstreamKeyId::new("dk1"),
        upstream_key_id: KeyId::new(KEY),
        session_id: "s1".to_owned(),
        provider: "opencode-go".to_owned(),
        protocol: ocp_pipeline_core::ProtocolFamily::AnthropicMessages,
        model: Some("kimi-k3".to_owned()),
        input_tokens: None,
        output_tokens: None,
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_micro_usd: None,
        billing_source: None,
        allowance: None,
        status: ocp_kernel_metering::UsageStatus::Completed,
        first_byte_ms: None,
        total_ms: 10,
        request_body: None,
        response_body: None,
    };
    let row = crate::requests::RequestRow::from_live(&entry, None);
    assert_eq!(row.upstream_key_id, KEY, "case=row exposes the key id");
    let filters = crate::RequestFilters {
        upstream_key: Some(KEY.to_owned()),
        ..Default::default()
    };
    assert!(filters.matches(&row), "case=match");
    let other = crate::RequestFilters {
        upstream_key: Some("ocuk_other".to_owned()),
        ..Default::default()
    };
    assert!(!other.matches(&row), "case=mismatch");

    // The default ring-buffer implementation filters without implementor changes.
    struct OneLog(crate::LiveRequest);
    impl crate::LiveRequestLog for OneLog {
        fn recent_all(&self) -> Vec<crate::LiveRequest> {
            vec![self.0.clone()]
        }
        fn recent_for_user(&self, _user: &UserId, _limit: usize) -> Vec<crate::LiveRequest> {
            Vec::new()
        }
    }
    let log = OneLog(entry);
    assert_eq!(
        crate::LiveRequestLog::recent_for_key(&log, &KeyId::new(KEY), 10).len(),
        1,
        "case=hit"
    );
    assert_eq!(
        crate::LiveRequestLog::recent_for_key(&log, &KeyId::new("ocuk_other"), 10).len(),
        0,
        "case=miss"
    );
}

#[tokio::test]
async fn model_filter_keeps_key_level_rates_on_key_totals() {
    // Errors and fleet totals carry no model dimension, so their
    // denominators and shares stay key-level under a model filter
    // (`04-usage-views.md` pool-key rule 4).
    let storage = seeded_storage().await;
    let view = assemble_on(&storage, Some("glm-5.3".to_owned())).await;
    assert_eq!(
        view.kpis.error_rate,
        Some(0.1),
        "case=10 errors of 100 key requests"
    );
    assert_eq!(
        view.kpis.traffic_share_percent,
        Some(50),
        "case=100 of 200 fleet requests"
    );
}

/// A last-known registry still reporting the key as active.
struct LastKnownActive;

impl crate::PoolRuntime for LastKnownActive {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        vec![KeyStatus::new(
            KeyId::new(KEY),
            KeyLifecycle::Active,
            3,
            UpstreamMeters::new(None, None, None),
        )]
    }
    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn set_free_models_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn remove_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {}
    fn last_known(&self) -> bool {
        true
    }
}

#[tokio::test]
async fn just_disabled_key_shows_disabled_before_the_next_sync() {
    let storage = InMemoryStorage::new();
    let record = StoredUpstreamKey::new(
        KeyId::new(KEY),
        UpstreamKeySecret::new(SECRET.to_owned()),
        false,
        NOW - 86_400,
    );
    storage
        .upsert_upstream_key(&record)
        .await
        .expect("seed key");
    let request = crate::pool_key_usage::PoolKeyUsageRequest {
        key: KeyId::new(KEY),
        period: Period::Hours24,
        model: None,
        supports_balance: false,
    };
    let view = crate::pool_key_usage::assemble(
        &storage,
        &storage,
        &LastKnownActive,
        &crate::NullLiveRequestLog,
        &admin(),
        &request,
        NOW,
    )
    .await
    .expect("assemble");
    assert_eq!(view.lifecycle, KeyLifecycle::Disabled, "case=stored wins");
    assert_eq!(
        view.disabled_reason,
        Some(DisableReason::Manual),
        "case=cause matches the pool list"
    );
    assert_eq!(view.sticky_sessions, 3, "case=runtime observation kept");
}
