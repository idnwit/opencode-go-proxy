//! SIGTERM is how a container runtime stops the proxy: usage metered since the
//! last rollup interval must still reach the console before the process ends.
#![cfg(unix)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::routing::{Router, post};
use ocp_app::{ProxyBinConfig, run_proxy};
use ocp_internal_api::{
    AliasTargetWire, AliasWire, AuthoritativeKeyWire, KeyMaterial, PoolSyncResponse, QuotaVerdict,
    UsageRollupRequest, ValidateResponse,
};
use ocp_mock_opencode_go::{Behavior, MockUpstream};

const SECRET: &str = "oc_sk_shutdownmaterial01";

type Rollups = Arc<Mutex<Vec<UsageRollupRequest>>>;

/// Fake console: allows every caller, serves one key and one alias, and
/// records every rollup batch.
async fn spawn_console(rollups: Rollups) -> String {
    let app = Router::new()
        .route("/proxy/auth/validate", post(validate))
        .route("/proxy/usage/report", post(accept))
        .route("/proxy/usage/rollup", post(rollup))
        .route("/proxy/pool/sync", post(sync))
        .with_state(rollups);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind console");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
    format!("http://{addr}")
}

async fn validate() -> Json<ValidateResponse> {
    Json(ValidateResponse::known(
        "user".to_owned(),
        "dk".to_owned(),
        true,
        QuotaVerdict::Allow,
    ))
}

async fn accept() -> Json<serde_json::Value> {
    Json(serde_json::json!({}))
}

async fn rollup(
    State(rollups): State<Rollups>,
    Json(request): Json<UsageRollupRequest>,
) -> Json<serde_json::Value> {
    rollups.lock().expect("rollups").push(request);
    Json(serde_json::json!({}))
}

async fn sync() -> Json<PoolSyncResponse> {
    let key = AuthoritativeKeyWire::new(
        "key-1".to_owned(),
        KeyMaterial::new(SECRET.to_owned()),
        true,
        None,
    );
    let alias = AliasWire::new(
        "gpt-test",
        vec![AliasTargetWire::new("opencode-go", "muse-large", 100)],
    );
    Json(PoolSyncResponse::new(vec![key]).with_aliases(vec![alias]))
}

/// Retries one inference until the freshly booted proxy serves it.
async fn serve_one_request(edge: &str) {
    let client = reqwest::Client::new();
    for _ in 0..50 {
        let response = client
            .post(format!("{edge}/openai/v1/chat/completions"))
            .header("authorization", "Bearer ocp_shutdowntoken0000000000000001")
            .body(r#"{"model":"gpt-test","stream":true,"messages":[]}"#)
            .send()
            .await;
        if let Ok(response) = response
            && response.status() == 200
        {
            response.text().await.expect("stream completes");
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("proxy never served");
}

#[tokio::test]
async fn sigterm_flushes_unreported_usage_before_exit() {
    // Holding a handler keeps a missed signal from killing the test process.
    let _handler =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("handler");
    let upstream =
        MockUpstream::spawn_on("127.0.0.1:0", vec![(SECRET.to_owned(), Behavior::Valid)]).await;
    let rollups = Rollups::default();
    let console = spawn_console(Arc::clone(&rollups)).await;
    let bind = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("probe");
        probe.local_addr().expect("addr").to_string()
    };
    let config = ProxyBinConfig::from_pairs([
        ("OCP_EDGE_BIND", bind.as_str()),
        ("OCP_UPSTREAM_BASE_URL", upstream.url()),
        ("OCP_CONSOLE_SERVICE_URL", console.as_str()),
        (
            "OCP_SERVICE_TOKEN_PROXY",
            "0123456789abcdef0123456789abcdef",
        ),
        ("OCP_USAGE_ROLLUP_INTERVAL_SECS", "3600"),
    ])
    .expect("config");
    let proxy = tokio::spawn(run_proxy(config));
    serve_one_request(&format!("http://{bind}")).await;
    assert!(
        rollups.lock().expect("rollups").is_empty(),
        "case=unflushed"
    );

    let pid = std::process::id().to_string();
    let sent = std::process::Command::new("kill")
        .args(["-TERM", &pid])
        .status()
        .expect("kill runs");
    assert!(sent.success(), "case=signal-sent");

    tokio::time::timeout(Duration::from_secs(9), proxy)
        .await
        .expect("case=exits-inside-the-container-stop-grace")
        .expect("no panic")
        .expect("clean shutdown");
    let requests: u64 = rollups
        .lock()
        .expect("rollups")
        .iter()
        .flat_map(|batch| batch.entries().iter().map(|entry| entry.requests()))
        .sum();
    assert_eq!(requests, 1, "case=usage-flushed-once");
}
