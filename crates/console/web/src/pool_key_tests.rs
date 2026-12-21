//! Pool-key usage detail page structure, auth, and empty-state tests over
//! the in-process harness with real ops metrics in the time-series store.

use axum::http::StatusCode;
use ocp_console_usecases::{ClockSource, RandomnessSource};
use ocp_kernel_keypool::{KeyId, KeyLifecycle, KeyStatus, UpstreamMeters};
use ocp_metrics_engine::{
    GaugeAggregate, HistogramValue, IngestPoint, Label, LabelSet, MetricName, SampleValue,
    SeriesKey,
};
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, TimeSeriesStore, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;
use tower::ServiceExt;

use crate::testsupport::{
    NOW, NoopUpstream, ProgrammableVerifier, VerdictKind, authed, body_string, get,
};
use crate::{ConsoleWeb, WebConfig, console_router};

const KEY: &str = "k1";
const SECRET: &str = "oc_sk_9f2abcdef1x7yzaa";

fn series(metric: &str, labels: &[(&str, &str)]) -> SeriesKey {
    let labels: Vec<Label> = labels
        .iter()
        .map(|(key, value)| Label::new(*key, *value).expect("label"))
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

async fn seeded_storage(with_metrics: bool) -> InMemoryStorage {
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
    if with_metrics {
        let points = vec![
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
                NOW - 7_200,
                42,
            ),
            counter(
                series(
                    "ocp_upstream_errors_total",
                    &[
                        ("upstream_key_id", KEY),
                        ("provider", "opencode-go"),
                        ("error_class", "rate_limited"),
                    ],
                ),
                NOW - 7_200,
                2,
            ),
            IngestPoint {
                series: series(
                    "ocp_ttft_ms",
                    &[
                        ("provider", "opencode-go"),
                        ("model", "kimi-k3"),
                        ("upstream_key_id", KEY),
                    ],
                ),
                timestamp_unix_s: NOW - 7_200,
                value: SampleValue::Histogram(
                    HistogramValue::new(vec![100, 500, 1_000], vec![8, 2, 0, 0], 1_000, 10)
                        .expect("histogram"),
                ),
            },
            IngestPoint {
                series: series(
                    "ocp_upstream_quota_remaining",
                    &[
                        ("upstream_key_id", KEY),
                        ("provider", "opencode-go"),
                        ("window", "rolling"),
                    ],
                ),
                timestamp_unix_s: NOW - 3_600,
                value: SampleValue::Gauge(GaugeAggregate::single(0.42, NOW - 3_600)),
            },
        ];
        storage
            .ingest_batch("b1", NOW, &points)
            .await
            .expect("ingest");
        storage
            .compact_and_prune(NOW, 7 * 86_400)
            .await
            .expect("compact");
    }
    crate::testsupport::seed_console_members(&storage).await;
    storage
}

fn router_for(kind: VerdictKind, storage: InMemoryStorage) -> axum::Router {
    let counter = std::sync::Arc::new(std::sync::Mutex::new(0u8));
    let randomness: RandomnessSource = Box::new(move || {
        let mut guard = counter.lock().expect("test lock");
        *guard = guard.wrapping_add(1);
        let mut state = u64::from(*guard) | 1;
        std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 256) as u8
        })
    });
    let clock: ClockSource = Box::new(|| NOW);
    let config = || {
        WebConfig::new("127.0.0.1:0".to_owned(), "http://localhost:3000".to_owned())
            .expect("valid config")
    };
    let status = KeyStatus::new(
        KeyId::new(KEY),
        KeyLifecycle::Active,
        3,
        UpstreamMeters::new(None, None, None),
    );
    let (pool, _, _) = crate::testsupport::FakePoolRuntime::new(vec![status]);
    let web = ConsoleWeb::new(
        storage,
        NoopUpstream,
        ProgrammableVerifier::new(kind),
        config(),
        randomness,
        clock,
        Box::new(pool),
    );
    console_router(web, config())
}

#[tokio::test]
async fn pool_key_detail_renders_unified_anatomy() {
    let router = router_for(VerdictKind::Admin, seeded_storage(true).await);
    let response = router
        .oneshot(authed("/admin/pool/keys/k1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    let cases = [
        ("oc_sk_9f2a…yzaa", "masked key in header"),
        ("pool key", "kind badge"),
        ("fe-badge fe-badge--ok", "active state pill"),
        ("aria-label=\"Period filter\"", "period selector"),
        ("aria-label=\"Model filter\"", "model filter"),
        ("option value=\"kimi-k3\"", "catalog-bounded model option"),
        ("Lifecycle", "kpi lifecycle"),
        ("Error rate", "kpi error rate"),
        ("429 incidents", "kpi 429"),
        ("Failovers", "kpi failovers"),
        ("Fleet share", "kpi share"),
        ("Traffic over time", "traffic panel"),
        ("data-fe-chart", "progressive chart hydration"),
        ("Model breakdown", "breakdown panel"),
        ("Upstream 5xx", "5xx column"),
        ("Errors by class", "errors chart"),
        (
            "does not respond to the model filter",
            "honest key-level note",
        ),
        ("TTFT quantiles", "ttft chart"),
        ("pooled provider p50", "pool reference label"),
        ("Upstream status", "serviceability panel"),
        ("rolling remaining", "rolling window meter"),
        ("Lifecycle facts", "lifecycle panel"),
        ("Sticky sessions", "sticky row"),
        ("Recent requests", "recent panel"),
        ("token counts are not metered", "honest tokens gap note"),
        ("42", "request total rendered"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
}

#[tokio::test]
async fn pool_key_detail_persists_period_and_model_in_urls() {
    let router = router_for(VerdictKind::Admin, seeded_storage(true).await);
    let response = router
        .oneshot(authed("/admin/pool/keys/k1?period=7d&model=kimi-k3"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    assert!(
        body.contains("period=24h&amp;model=kimi-k3") || body.contains("period=24h&model=kimi-k3"),
        "case=period links keep the model filter"
    );
    assert!(
        body.contains("option value=\"kimi-k3\" selected"),
        "case=model select reflects filter: {body}"
    );
}

#[tokio::test]
async fn pool_key_detail_empty_ops_data_is_honest_not_error() {
    let router = router_for(VerdictKind::Admin, seeded_storage(false).await);
    let response = router
        .oneshot(authed("/admin/pool/keys/k1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=still renders");
    let body = body_string(response).await;
    assert!(
        body.contains("No ops metrics for this key"),
        "case=honest empty anatomy"
    );
    assert!(
        body.contains("never backfilled"),
        "case=no fabricated history"
    );
}

#[tokio::test]
async fn pool_key_detail_unknown_key_is_404_and_member_is_403() {
    let router = router_for(VerdictKind::Admin, seeded_storage(true).await);
    let response = router
        .oneshot(authed("/admin/pool/keys/ocuk_missing"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::NOT_FOUND, "case=unknown 404");

    let member = router_for(VerdictKind::Member, seeded_storage(true).await);
    let response = member
        .oneshot(authed("/admin/pool/keys/k1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "case=member 403");
}

#[tokio::test]
async fn pool_key_detail_unauthenticated_redirects() {
    let router = router_for(VerdictKind::Admin, seeded_storage(true).await);
    let response = router
        .oneshot(get("/admin/pool/keys/k1"))
        .await
        .expect("response");
    assert!(
        response.status().is_redirection(),
        "case=unauthenticated redirects to sign-in"
    );
}
