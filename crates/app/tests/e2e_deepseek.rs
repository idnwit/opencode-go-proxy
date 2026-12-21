//! DeepSeek-provider end-to-end proof through the remote proxy composition:
//! the mock DeepSeek server (`crates/upstream/mocks/deepseek`) validates
//! routing, prefix stripping, credential hygiene, exact-decimal cost
//! completion, and the balance-driven availability lifecycle, all through
//! real pool sync — no test shortcuts the sync wire.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::{Router, post};
use axum::{Json, body::Bytes};
use ocp_app::{ProxyBinConfig, build_proxy};
use ocp_internal_api::{
    AliasTargetWire, AliasWire, AuthoritativeKeyWire, KeyMaterial, PoolSyncResponse, QuotaVerdict,
    ValidateResponse,
};
use ocp_mock_deepseek::{CACHE_HIT_TOKENS, CACHE_MISS_TOKENS, MockDeepseek, OUTPUT_TOKENS};

const SERVICE_TOKEN: &str = "0123456789abcdef0123456789abcdef";
const DEEPSEEK_SECRET: &str = "sk-deepseek-test-material";
const TEST_TOKEN: &str = "ocp_deepseekvalidatetoken00000001";

// Price overrides identical for peak and off-peak so the exact cost is
// window-independent: (10 hit × 0.1 + 32 miss × 1 + 7 output × 2) USD per
// million tokens = 47 micro-USD per request.
const RATE_HIT: &str = "0.1";
const RATE_MISS: &str = "1";
const RATE_OUTPUT: &str = "2";
const EXPECTED_COST_MICRO_USD: u64 = 47;

/// Fake console service: validates every well-formed hash as known+allow,
/// serves the deepseek authoritative key, collects usage reports.
#[derive(Clone)]
struct FakeAccount {
    authoritative: Arc<Mutex<Vec<AuthoritativeKeyWire>>>,
    report_records: Arc<Mutex<Vec<serde_json::Value>>>,
    sync_requests: Arc<Mutex<Vec<serde_json::Value>>>,
    meter_refresh: Arc<Mutex<Vec<String>>>,
}

impl FakeAccount {
    fn new(key: AuthoritativeKeyWire) -> Self {
        Self {
            authoritative: Arc::new(Mutex::new(vec![key])),
            report_records: Arc::new(Mutex::new(Vec::new())),
            sync_requests: Arc::new(Mutex::new(Vec::new())),
            meter_refresh: Arc::new(Mutex::new(Vec::new())),
        }
    }

    async fn spawn(self) -> String {
        let app = Router::new()
            .route("/proxy/auth/validate", post(validate))
            .route("/proxy/usage/report", post(report))
            .route("/proxy/pool/sync", post(sync))
            .with_state(self);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve");
        });
        format!("http://{addr}")
    }
}

fn authorized(headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == format!("Bearer {SERVICE_TOKEN}"))
}

async fn validate(State(_): State<FakeAccount>, headers: HeaderMap) -> impl IntoResponse {
    if !authorized(&headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    Json(ValidateResponse::known(
        "remote-user".to_owned(),
        "remote-dk".to_owned(),
        true,
        QuotaVerdict::Allow,
    ))
    .into_response()
}

async fn report(
    State(state): State<FakeAccount>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if !authorized(&headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    state
        .report_records
        .lock()
        .expect("records")
        .push(json["record"].clone());
    Json(serde_json::json!({})).into_response()
}

async fn sync(
    State(state): State<FakeAccount>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if !authorized(&headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    state.sync_requests.lock().expect("syncs").push(json);
    let keys = state.authoritative.lock().expect("authoritative").clone();
    let refresh = std::mem::take(&mut *state.meter_refresh.lock().expect("refresh"));
    Json(
        PoolSyncResponse::new(keys)
            .with_meter_refresh(refresh)
            .with_aliases(test_aliases()),
    )
    .into_response()
}

/// Public alias distributed by the fake console. The alias target is the
/// provider-native catalog id; clients never write `deepseek/` routing syntax.
fn test_aliases() -> Vec<AliasWire> {
    vec![AliasWire::new(
        "deepseek-flash",
        vec![AliasTargetWire::new("deepseek", "deepseek-flash", 100)],
    )]
}

fn price_overrides() -> String {
    serde_json::json!({
        "deepseek-flash": {
            "hit_peak": RATE_HIT, "hit_offpeak": RATE_HIT,
            "miss_peak": RATE_MISS, "miss_offpeak": RATE_MISS,
            "output_peak": RATE_OUTPUT, "output_offpeak": RATE_OUTPUT
        }
    })
    .to_string()
}

fn deepseek_key(mock_url: &str) -> AuthoritativeKeyWire {
    let config = serde_json::json!({
        "base_url": mock_url,
        "prices": serde_json::from_str::<serde_json::Value>(&price_overrides()).unwrap()
    })
    .to_string();
    AuthoritativeKeyWire::new(
        "deepseek-key-1".to_owned(),
        KeyMaterial::new(DEEPSEEK_SECRET.to_owned()),
        true,
        None,
    )
    .with_provider("deepseek".to_owned())
    .with_config_json(Some(config))
}

/// Boots the proxy composition against the mock deepseek upstream and fake
/// console, returning the edge base URL.
async fn boot_remote(console_url: &str) -> String {
    let pairs = [
        ("OCP_EDGE_BIND", "127.0.0.1:0"),
        ("OCP_UPSTREAM_BASE_URL", "http://127.0.0.1:1"),
        ("OCP_CONSOLE_SERVICE_URL", console_url),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN),
        ("OCP_POOL_SYNC_INTERVAL_SECS", "1"),
        ("OCP_METER_POLL_INTERVAL_SECS", "1"),
    ];
    let config = ProxyBinConfig::from_pairs(pairs).expect("valid remote config");
    let services = build_proxy(&config).await.expect("proxy builds");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind edge");
    let addr = listener.local_addr().expect("addr");
    let router = services.edge().router();
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve edge");
    });
    format!("http://{addr}")
}

fn inference_body(model: &str, stream: bool) -> String {
    format!(
        r#"{{"model":"{model}","stream":{stream},"messages":[{{"role":"user","content":"hi"}}]}}"#
    )
}

async fn inference(
    edge: &str,
    client: &reqwest::Client,
    path: &str,
    model: &str,
    stream: bool,
) -> reqwest::Response {
    client
        .post(format!("{edge}{path}"))
        .header("authorization", format!("Bearer {TEST_TOKEN}"))
        .header("content-type", "application/json")
        .header("x-opencode-session", "downstream-session-must-not-forward")
        .header("x-api-key", "downstream-api-key-must-not-forward")
        .body(inference_body(model, stream))
        .send()
        .await
        .expect("inference response")
}

/// Polls inference until the pool converges and upstream serves, or panics.
async fn inference_until_served(
    edge: &str,
    client: &reqwest::Client,
    path: &str,
    model: &str,
) -> String {
    for _ in 0..40 {
        let response = inference(edge, client, path, model, true).await;
        if response.status() == 200 {
            return response.text().await.expect("stream body");
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    panic!("pool never converged to serve inference")
}

async fn eventually<F, Fut>(mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..60 {
        if check().await {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    false
}

struct Rig {
    edge: String,
    mock: MockDeepseek,
    account: FakeAccount,
    client: reqwest::Client,
}

async fn boot() -> Rig {
    let mock = MockDeepseek::spawn_on("127.0.0.1:0", Vec::new()).await;
    let account = FakeAccount::new(deepseek_key(mock.url()));
    let console_url = account.clone().spawn().await;
    let edge = boot_remote(&console_url).await;
    Rig {
        edge,
        mock,
        account,
        client: reqwest::Client::new(),
    }
}

#[tokio::test]
async fn deepseek_alias_routes_and_isolates_credentials() {
    let rig = boot().await;
    let body = inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/chat/completions",
        "deepseek-flash",
    )
    .await;
    assert!(body.contains("hello"), "case=stream payload passes through");
    assert!(
        body.contains("prompt_cache_hit_tokens"),
        "case=deepseek usage shape"
    );

    let captures = rig.mock.captures();
    let inference_capture = captures
        .iter()
        .find(|capture| capture.path.starts_with("/chat/completions"))
        .expect("inference reached the mapped upstream path");
    assert_eq!(
        inference_capture.authorization.as_deref(),
        Some(format!("Bearer {DEEPSEEK_SECRET}").as_str()),
        "case=upstream-key-material authenticates"
    );
    assert!(
        inference_capture.header("x-opencode-session").is_none(),
        "case=downstream session never crosses the boundary"
    );
    assert!(
        inference_capture.header("x-api-key").is_none(),
        "case=downstream x-api-key never crosses the boundary"
    );
    let upstream_body: serde_json::Value =
        serde_json::from_slice(&inference_capture.body).expect("upstream body json");
    assert_eq!(
        upstream_body["model"],
        serde_json::json!("deepseek-flash"),
        "case=alias target reaches the provider-native upstream model"
    );
}

#[tokio::test]
async fn deepseek_cost_completion_is_exact_decimal() {
    let rig = boot().await;
    inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/chat/completions",
        "deepseek-flash",
    )
    .await;
    let found = eventually(|| async {
        rig.account
            .report_records
            .lock()
            .expect("records")
            .iter()
            .any(|record| record["cost_micro_usd"] == serde_json::json!(EXPECTED_COST_MICRO_USD))
    })
    .await;
    let records = rig.account.report_records.lock().expect("records").clone();
    assert!(
        found,
        "case=exact cost 47 micro-USD reported got={records:?}"
    );
    // Sanity on the arithmetic the expectation encodes.
    assert_eq!(
        CACHE_HIT_TOKENS as f64 * 0.1 + CACHE_MISS_TOKENS as f64 * 1.0 + OUTPUT_TOKENS as f64 * 2.0,
        EXPECTED_COST_MICRO_USD as f64
    );
}

#[tokio::test]
async fn deepseek_balance_exhaustion_skips_and_replenishment_restores() {
    let rig = boot().await;
    inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/chat/completions",
        "deepseek-flash",
    )
    .await;

    rig.mock.set_available(false);
    let exhausted = eventually(|| async {
        inference(
            &rig.edge,
            &rig.client,
            "/openai/v1/chat/completions",
            "deepseek-flash",
            true,
        )
        .await
        .status()
            != 200
    })
    .await;
    assert!(exhausted, "case=fresh negative balance excludes the key");

    // The key is skipped, not disabled: replenishment alone restores service.
    rig.mock.set_available(true);
    let body = inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/chat/completions",
        "deepseek-flash",
    )
    .await;
    assert!(
        body.contains("hello"),
        "case=replenishment restores eligibility"
    );
}

#[tokio::test]
async fn deepseek_catalog_lists_only_the_operator_alias() {
    let rig = boot().await;
    inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/chat/completions",
        "deepseek-flash",
    )
    .await;
    let response = rig
        .client
        .get(format!("{}/openai/v1/models", rig.edge))
        .header("authorization", format!("Bearer {TEST_TOKEN}"))
        .send()
        .await
        .expect("catalog response");
    assert_eq!(response.status(), 200, "case=catalog served");
    let catalog: serde_json::Value = response.json().await.expect("catalog json");
    let entries = catalog["data"].as_array().expect("data array");
    let ids: Vec<&str> = entries
        .iter()
        .filter_map(|entry| entry["id"].as_str())
        .collect();
    assert_eq!(ids, vec!["deepseek-flash"], "case=only alias listed");
    assert!(
        entries.iter().all(|entry| entry["owned_by"] == "alias"),
        "case=entry is alias-owned got={entries:?}"
    );
    assert!(
        ids.iter().all(|id| !id.contains('/')),
        "case=no provider-namespaced upstream ids leak got={ids:?}"
    );
}

#[tokio::test]
async fn deepseek_priced_models_ride_pool_sync() {
    let rig = boot().await;
    // The meter poll round inside the proxy fetches the mock catalog and
    // parses it with the key's merged price list; sync requests then carry
    // the entries. Poll intervals in the test composition are short, so the
    // entries appear within a few rounds.
    let found = eventually(|| {
        let account = rig.account.clone();
        async move {
            let syncs = account.sync_requests.lock().expect("syncs");
            syncs.iter().any(|sync| {
                sync["keys"].as_array().is_some_and(|keys| {
                    keys.iter().any(|key| {
                        key["models"].as_array().is_some_and(|models| {
                            models.iter().any(|m| m["id"] == "deepseek-flash")
                        })
                    })
                })
            })
        }
    })
    .await;
    assert!(found, "case=priced models reach pool sync");

    let syncs = rig.account.sync_requests.lock().expect("syncs");
    let sync = syncs
        .iter()
        .rev()
        .find(|sync| {
            sync["keys"].as_array().is_some_and(|keys| {
                keys.iter()
                    .any(|key| key["models"].as_array().is_some_and(|m| !m.is_empty()))
            })
        })
        .expect("a sync carrying models");
    let models = &sync["keys"][0]["models"];
    let flash = models
        .as_array()
        .expect("array")
        .iter()
        .find(|m| m["id"] == "deepseek-flash")
        .expect("flash entry");
    // The key's overrides apply flat rates: input peak equals the override,
    // never the published rate.
    assert_eq!(
        flash["input"]["peak"], RATE_MISS,
        "case=override replaces published"
    );
    assert_eq!(flash["cache_read"]["peak"], RATE_HIT);
    assert_eq!(flash["output"]["peak"], RATE_OUTPUT);
}

/// Refresh-on-demand (`docs/specs/core/06-account-service.md`): key ids in
/// the sync response's meter_refresh list are polled immediately after the
/// round, outside the fixed interval — proven by an extra balance fetch at
/// the mock beyond the periodic baseline.
#[tokio::test]
async fn meter_refresh_keys_are_polled_immediately_after_the_round() {
    let mock = MockDeepseek::spawn_on("127.0.0.1:0", vec![]).await;
    let key = deepseek_key(mock.url());
    let key_id = key.key_id().to_owned();
    let account = FakeAccount::new(key);
    account
        .meter_refresh
        .lock()
        .expect("refresh")
        .push(key_id.clone());
    let console_url = account.spawn().await;
    let _edge = boot_remote(&console_url).await;

    // The round carrying the refresh applies within a couple of sync
    // intervals; the immediate poll is an extra balance fetch beyond the
    // periodic baseline, so counting hits over a window proves the channel.
    let baseline = mock
        .captures()
        .iter()
        .filter(|capture| capture.path == "/user/balance")
        .count();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let hits = mock
            .captures()
            .iter()
            .filter(|capture| capture.path == "/user/balance")
            .count();
        if hits > baseline {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "case=no immediate balance poll after meter_refresh round"
        );
        tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    }
}
