//! End-to-end verification of `POST /proxy/usage/rollup` dual-write into
//! `UsageStore` (`usage_rollups`) and `TimeSeriesStore` (`ts_samples`),
//! including idempotent batch replay.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use ocp_app::{ConsoleBinConfig, build_console};
use ocp_internal_api::{ProtocolWire, UsageRollupEntryWire, UsageRollupRequest};
use ocp_kernel_accounts::UserId;
use ocp_metrics_engine::{Aggregation, LabelMatcher, MetricName, RangeQuery, Resolution};
use ocp_storage_contract::{TimeSeriesStore, UsageGroup, UsageQuery, UsageStore};

const SERVICE_TOKEN_PROXY: &str = "ts-dual-write-proxy-token-32-chars!";
const DEV_EMAIL: &str = "dev@example.com";

static TEMP_DB_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDb {
    path: PathBuf,
}

impl TempDb {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_DB_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("ocp-{tag}-{}-{nanos}-{seq}.sqlite", std::process::id());
        Self {
            path: std::env::temp_dir().join(name),
        }
    }

    fn sqlite_url(&self) -> String {
        format!("sqlite:{}", self.path.display())
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_file(format!("{}-wal", self.path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", self.path.display()));
    }
}

fn utc_day_start_unix_s(year: i64, month: u32, day: u32) -> u64 {
    let m = i64::from(month);
    let d = i64::from(day);
    let y = year - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400).expect("valid post-epoch UTC day")
}

fn console_config(database_url: &str) -> ConsoleBinConfig {
    ConsoleBinConfig::from_pairs([
        ("OCP_CONSOLE_BIND", "127.0.0.1:0"),
        ("OCP_DATABASE_URL", database_url),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN_PROXY),
        ("OCP_DEV_AUTH_EMAIL", DEV_EMAIL),
    ])
    .expect("valid console config")
}

async fn spawn(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("test server");
    });
    (format!("http://{addr}"), handle)
}

async fn stop(handle: tokio::task::JoinHandle<()>) {
    handle.abort();
    let join = handle.await;
    assert!(join.is_err(), "case=server-aborted");
}

async fn query_scalar_sum<S: TimeSeriesStore>(
    store: &S,
    metric_name: &str,
    user_id: &str,
    from_unix_s: u64,
    to_unix_s: u64,
) -> f64 {
    let query = RangeQuery::new(
        MetricName::new(metric_name).expect("valid metric name"),
        vec![LabelMatcher::Eq("user_id".to_owned(), user_id.to_owned())],
        from_unix_s,
        to_unix_s,
        Some(Resolution::Minute),
        Vec::new(),
        Aggregation::Sum,
    )
    .expect("valid range query");
    let streams = store
        .query_range(&query)
        .await
        .expect("query_range succeeds");
    assert_eq!(
        streams.len(),
        1,
        "case=single-aggregated-stream metric={metric_name}"
    );
    streams[0].points.iter().map(|pt| pt.value).sum()
}

async fn query_token_kinds<S: TimeSeriesStore>(
    store: &S,
    user_id: &str,
    from_unix_s: u64,
    to_unix_s: u64,
) -> BTreeMap<String, f64> {
    let query = RangeQuery::new(
        MetricName::new("ocp_tokens_total").expect("valid metric name"),
        vec![LabelMatcher::Eq("user_id".to_owned(), user_id.to_owned())],
        from_unix_s,
        to_unix_s,
        Some(Resolution::Minute),
        vec!["token_kind".to_owned()],
        Aggregation::Sum,
    )
    .expect("valid range query");
    let streams = store
        .query_range(&query)
        .await
        .expect("query_range succeeds");
    streams
        .into_iter()
        .map(|stream| {
            let kind = stream
                .labels
                .get("token_kind")
                .expect("token_kind label present")
                .to_owned();
            let sum: f64 = stream.points.iter().map(|pt| pt.value).sum();
            (kind, sum)
        })
        .collect()
}

async fn assert_dual_written_state<S: UsageStore + TimeSeriesStore>(
    storage: &S,
    user_id: &str,
    day_start_s: u64,
    day_end_s: u64,
    ts_from_s: u64,
    ts_to_s: u64,
) {
    let usage_query = UsageQuery::new(
        Some(UserId::new(user_id)),
        day_start_s * 1_000,
        day_end_s * 1_000,
        UsageGroup::User,
    )
    .expect("valid usage query");
    let rows = storage
        .query_usage(&usage_query)
        .await
        .expect("query_usage succeeds");
    assert_eq!(rows.len(), 1, "case=usage-rollup-row-present");
    let row = &rows[0];
    assert_eq!(row.group(), user_id, "case=usage-user-id");
    assert_eq!(row.requests(), 4, "case=usage-completed-or-incomplete");
    assert_eq!(row.incomplete_requests(), 1, "case=usage-incomplete");
    assert_eq!(row.failed_requests(), 1, "case=usage-failed");
    assert_eq!(row.input_tokens(), 100, "case=usage-input-tokens");
    assert_eq!(row.output_tokens(), 200, "case=usage-output-tokens");
    assert_eq!(row.reasoning_tokens(), 10, "case=usage-reasoning-tokens");
    assert_eq!(row.cache_read_tokens(), 20, "case=usage-cache-read-tokens");
    assert_eq!(
        row.cache_write_tokens(),
        30,
        "case=usage-cache-write-tokens"
    );
    assert_eq!(row.cost_micro_usd(), 450, "case=usage-cost-micro-usd");
    assert_eq!(row.allowance(), 2, "case=usage-allowance");

    let req_total =
        query_scalar_sum(storage, "ocp_requests_total", user_id, ts_from_s, ts_to_s).await;
    assert_eq!(req_total, 5.0, "case=ts-requests-total");

    let tokens_by_kind = query_token_kinds(storage, user_id, ts_from_s, ts_to_s).await;
    assert_eq!(
        tokens_by_kind.get("input").copied(),
        Some(100.0),
        "case=ts-tokens-input"
    );
    assert_eq!(
        tokens_by_kind.get("output").copied(),
        Some(200.0),
        "case=ts-tokens-output"
    );
    assert_eq!(
        tokens_by_kind.get("reasoning").copied(),
        Some(10.0),
        "case=ts-tokens-reasoning"
    );
    assert_eq!(
        tokens_by_kind.get("cache_read").copied(),
        Some(20.0),
        "case=ts-tokens-cache-read"
    );
    assert_eq!(
        tokens_by_kind.get("cache_write").copied(),
        Some(30.0),
        "case=ts-tokens-cache-write"
    );

    let cost_total = query_scalar_sum(
        storage,
        "ocp_cost_micro_usd_total",
        user_id,
        ts_from_s,
        ts_to_s,
    )
    .await;
    assert_eq!(cost_total, 450.0, "case=ts-cost-micro-usd-total");
}

#[tokio::test]
async fn proxy_usage_rollup_dual_writes_and_dedupes_replayed_batch() {
    let db = TempDb::new("ts-dual-write");
    let config = console_config(&db.sqlite_url());
    let services = build_console(&config).await.expect("build console");
    let (url, handle) = spawn(services.router()).await;
    let client = reqwest::Client::new();

    let user_id = "user-ts-1";
    let day_start_s = utc_day_start_unix_s(2026, 12, 17);
    let day_end_s = day_start_s + 86_400;

    let entry = UsageRollupEntryWire::new(
        "2026-12-17".to_owned(),
        user_id.to_owned(),
        "dk-ts-1".to_owned(),
        Some("gpt-5".to_owned()),
        ProtocolWire::Responses,
        5,
        4,
        100,
        200,
        10,
        20,
        30,
        450,
        2,
    )
    .with_provider("opencode-go")
    .with_extended_metrics(1, 1, 300, 4, 2400, 1800, 190, 3);
    let request = UsageRollupRequest::new("batch-ts-dual-write-1".to_owned(), vec![entry]);

    // Minute-grain dual-write stamps points at the batch wall-clock minute,
    // so time-series queries scan a window around the real clock instead of
    // the rollup's utc_day.
    let ts_from_s = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs()
        .saturating_sub(120);
    let ts_to_s = ts_from_s + 7_200;

    let first = client
        .post(format!("{url}/proxy/usage/rollup"))
        .bearer_auth(SERVICE_TOKEN_PROXY)
        .json(&request)
        .send()
        .await
        .expect("first rollup response");
    assert_eq!(first.status(), 200, "case=first-rollup-http-200");

    assert_dual_written_state(
        services.storage(),
        user_id,
        day_start_s,
        day_end_s,
        ts_from_s,
        ts_to_s,
    )
    .await;

    let replay = client
        .post(format!("{url}/proxy/usage/rollup"))
        .bearer_auth(SERVICE_TOKEN_PROXY)
        .json(&request)
        .send()
        .await
        .expect("replay rollup response");
    assert_eq!(replay.status(), 200, "case=replay-rollup-http-200");

    assert_dual_written_state(
        services.storage(),
        user_id,
        day_start_s,
        day_end_s,
        ts_from_s,
        ts_to_s,
    )
    .await;

    stop(handle).await;
}
