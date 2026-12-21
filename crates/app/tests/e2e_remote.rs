//! Remote-mode end-to-end proof: the real proxy binary composition validates
//! callers, syncs the pool, and reports usage entirely through the console
//! service `/proxy/*` API — the forwarder never touches storage.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::HeaderMap;
use axum::response::IntoResponse;
use axum::routing::{Router, post};
use axum::{Json, body::Bytes};
use ocp_app::{ProxyBinConfig, build_proxy};
use ocp_internal_api::{
    AliasTargetWire, AliasWire, AuthoritativeKeyWire, KeyMaterial, PoolSyncRequest,
    PoolSyncResponse, QuotaVerdict, ValidateResponse,
};

mod e2e {
    // This binary uses only the success path of the shared fake; the
    // behavior-table variants serve the other e2e binaries.
}

use ocp_mock_opencode_go::{Behavior, MockUpstream};

const SERVICE_TOKEN: &str = "0123456789abcdef0123456789abcdef";
const UPSTREAM_SECRET: &str = "oc_sk_remotekeymaterial1";

/// Fake console service: validates every well-formed hash as known+allow,
/// serves one authoritative upstream key, collects usage reports.
#[derive(Clone)]
struct FakeAccount {
    validate_posts: Arc<Mutex<usize>>,
    validate_hashes: Arc<Mutex<Vec<String>>>,
    sync_posts: Arc<Mutex<usize>>,
    report_records: Arc<Mutex<Vec<serde_json::Value>>>,
    authoritative: Arc<Mutex<Vec<AuthoritativeKeyWire>>>,
    sync_failures: Arc<Mutex<bool>>,
    validate_failures: Arc<Mutex<bool>>,
}

impl FakeAccount {
    fn new() -> Self {
        Self {
            validate_posts: Arc::new(Mutex::new(0)),
            validate_hashes: Arc::new(Mutex::new(Vec::new())),
            sync_posts: Arc::new(Mutex::new(0)),
            report_records: Arc::new(Mutex::new(Vec::new())),
            authoritative: Arc::new(Mutex::new(vec![AuthoritativeKeyWire::new(
                "remote-key-1".to_owned(),
                KeyMaterial::new(UPSTREAM_SECRET.to_owned()),
                true,
                None,
            )])),
            sync_failures: Arc::new(Mutex::new(false)),
            validate_failures: Arc::new(Mutex::new(false)),
        }
    }

    /// Replaces the authoritative key set subsequent sync rounds serve.
    fn set_authoritative(&self, keys: Vec<AuthoritativeKeyWire>) {
        *self.authoritative.lock().expect("authoritative") = keys;
    }

    /// Makes every subsequent sync round fail 500.
    fn fail_sync(&self, fail: bool) {
        *self.sync_failures.lock().expect("failures") = fail;
    }

    /// Makes every subsequent validation round fail 500 while pool sync keeps
    /// serving the last-known authoritative state.
    fn fail_validate(&self, fail: bool) {
        *self.validate_failures.lock().expect("validate failures") = fail;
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

async fn validate(
    State(state): State<FakeAccount>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if !authorized(&headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    if *state.validate_failures.lock().expect("validate failures") {
        return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    *state.validate_posts.lock().expect("posts") += 1;
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    if let Some(hash) = json["key_hash"].as_str() {
        state
            .validate_hashes
            .lock()
            .expect("hashes")
            .push(hash.to_owned());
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
    Json(_request): Json<PoolSyncRequest>,
) -> impl IntoResponse {
    if !authorized(&headers) {
        return axum::http::StatusCode::UNAUTHORIZED.into_response();
    }
    *state.sync_posts.lock().expect("posts") += 1;
    if *state.sync_failures.lock().expect("failures") {
        return axum::http::StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let keys = state.authoritative.lock().expect("authoritative").clone();
    Json(PoolSyncResponse::new(keys).with_aliases(test_aliases())).into_response()
}

/// The operator-configured public alias the fake account authoritatively
/// distributes. Its target is catalog-backed (`muse-large`) so availability
/// remains positive after the provider catalog poll becomes known.
fn test_aliases() -> Vec<AliasWire> {
    vec![AliasWire::new(
        "gpt-test",
        vec![AliasTargetWire::new("opencode-go", "muse-large", 100)],
    )]
}

/// Boots the proxy composition against the given fake upstream and console
/// service, returning the edge base URL.
async fn boot_remote(upstream_url: &str, console_url: &str) -> String {
    let pairs = [
        ("OCP_EDGE_BIND", "127.0.0.1:0"),
        ("OCP_UPSTREAM_BASE_URL", upstream_url),
        ("OCP_CONSOLE_SERVICE_URL", console_url),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN),
        ("OCP_POOL_SYNC_INTERVAL_SECS", "1"),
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

const TEST_TOKEN: &str = "ocp_remotevalidatetoken00000000001";

/// Fires one chat-completions request per poll round until the pool
/// converges and upstream serves, returning the successful stream body.
///
/// Before the first successful sync the alias table is empty, so strict
/// admission rejects 400 ValidationError; once an alias exists but its pool is
/// still empty, inference fails closed with 503. Convergence takes at most
/// one interval.
async fn inference_until_served(edge: &str, token: &str, client: &reqwest::Client) -> String {
    for _ in 0..30 {
        let response = client
            .post(format!("{edge}/openai/v1/chat/completions"))
            .header("authorization", format!("Bearer {token}"))
            .header("content-type", "application/json")
            .body(r#"{"model":"gpt-test","stream":true,"messages":[]}"#)
            .send()
            .await
            .expect("inference response");
        if response.status() == 200 {
            return response.text().await.expect("stream body");
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    panic!("pool never converged to serve inference")
}

/// Waits until the upstream capture log shows a request authenticated with
/// the given key material, or panics after the polling window.
async fn wait_for_upstream_material(fake: &MockUpstream, secret: &str) {
    for _ in 0..30 {
        if fake.captures().iter().any(|capture| {
            capture
                .authorization
                .as_deref()
                .is_some_and(|value| value.contains(secret))
        }) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    panic!("upstream never saw material ending in {secret:?}")
}

#[tokio::test]
async fn remote_mode_validates_serves_syncs_and_reports() {
    let fake_upstream = MockUpstream::spawn_on(
        "127.0.0.1:0",
        vec![(UPSTREAM_SECRET.to_owned(), Behavior::Valid)],
    )
    .await;
    let account = FakeAccount::new();
    let account_url = account.clone().spawn().await;

    let edge = boot_remote(fake_upstream.url(), account_url.as_str()).await;

    let client = reqwest::Client::new();
    // Any well-formed downstream token: the fake console service validates
    // every hash as known+allow, and the proxy never sees local storage.
    let token = "ocp_remotevalidatetoken00000000001";
    let body = inference_until_served(&edge, token, &client).await;
    assert!(body.contains("data:"), "case=stream-passes got={body}");

    // Validate crossed the wire with the SHA-256 hash of the downstream key.
    let expected_hash = {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(token.as_bytes());
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    assert!(
        account
            .validate_hashes
            .lock()
            .expect("hashes")
            .iter()
            .any(|hash| hash == &expected_hash),
        "case=validate-hash-on-wire"
    );

    // The sync loop ran and upstream received the authoritative key material.
    assert!(
        *account.sync_posts.lock().expect("sync") >= 1,
        "case=sync-loop-ran"
    );
    let captures = fake_upstream.captures();
    assert!(
        captures.iter().any(|capture| capture
            .authorization
            .as_deref()
            .is_some_and(|value| value.contains(UPSTREAM_SECRET))),
        "case=upstream-key-material-from-sync got={captures:?}"
    );

    // The usage report arrived off the response path.
    tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    let records = account.report_records.lock().expect("records").clone();
    assert_eq!(records.len(), 1, "case=exactly-one-report got={records:?}");
    assert_eq!(
        records[0]["user_id"],
        serde_json::json!("remote-user"),
        "case=remote-attribution"
    );
    assert_eq!(
        records[0]["upstream_key_id"],
        serde_json::json!("remote-key-1"),
        "case=authoritative-key-attribution"
    );
}

#[tokio::test]
async fn remote_mode_rejects_when_console_validation_fails() {
    // Validation fails closed after the alias table has synced: every
    // inference request rejects 503 ConsoleServiceUnreachableError.
    let fake_upstream = MockUpstream::spawn_on(
        "127.0.0.1:0",
        vec![(UPSTREAM_SECRET.to_owned(), Behavior::Valid)],
    )
    .await;
    let account = FakeAccount::new();
    let account_url = account.clone().spawn().await;
    let edge = boot_remote(fake_upstream.url(), account_url.as_str()).await;
    let client = reqwest::Client::new();
    inference_until_served(&edge, TEST_TOKEN, &client).await;

    account.fail_validate(true);
    let response = client
        .post(format!("{edge}/openai/v1/chat/completions"))
        .header("authorization", format!("Bearer {TEST_TOKEN}"))
        .header("content-type", "application/json")
        .body(r#"{"model":"gpt-test","stream":true,"messages":[]}"#)
        .send()
        .await
        .expect("inference response");
    assert_eq!(response.status(), 503, "case=fail-closed-503");
    let body = response.text().await.expect("error body");
    assert!(
        body.contains("ConsoleServiceUnreachableError"),
        "case=envelope-type got={body}"
    );

    let catalog = client
        .get(format!("{edge}/openai/v1/models"))
        .header("authorization", format!("Bearer {TEST_TOKEN}"))
        .send()
        .await
        .expect("catalog response");
    assert_eq!(
        catalog.status(),
        503,
        "case=catalog validation also fails closed"
    );
}

#[tokio::test]
async fn pool_sync_reconciles_key_rotation_through_the_loop() {
    // docs/specs/core/06-account-service.md pool-sync rule 1: pool changes
    // propagate within one interval — an authoritative rotation removes the
    // old key and serves the new one without any restart.
    const ROTATED_SECRET: &str = "oc_sk_rotatedkeymaterial";
    let fake_upstream = MockUpstream::spawn_on(
        "127.0.0.1:0",
        vec![
            (UPSTREAM_SECRET.to_owned(), Behavior::Valid),
            (ROTATED_SECRET.to_owned(), Behavior::Valid),
        ],
    )
    .await;
    let account = FakeAccount::new();
    let account_url = account.clone().spawn().await;
    let edge = boot_remote(fake_upstream.url(), account_url.as_str()).await;
    let client = reqwest::Client::new();

    inference_until_served(&edge, TEST_TOKEN, &client).await;
    wait_for_upstream_material(&fake_upstream, UPSTREAM_SECRET).await;

    // Rotate: the authoritative set drops remote-key-1 entirely.
    account.set_authoritative(vec![AuthoritativeKeyWire::new(
        "remote-key-2".to_owned(),
        KeyMaterial::new(ROTATED_SECRET.to_owned()),
        true,
        None,
    )]);

    // Let one full sync interval apply the rotation, then the new key must
    // serve traffic — proof that the removal of the old key did not exhaust
    // the pool.
    tokio::time::sleep(std::time::Duration::from_millis(2_500)).await;
    let captures_before = fake_upstream.captures().len();
    let body = inference_until_served(&edge, TEST_TOKEN, &client).await;
    assert!(
        body.contains("data:"),
        "case=post-rotation-served got={body}"
    );
    wait_for_upstream_material(&fake_upstream, ROTATED_SECRET).await;
    // The rotated material arrived only in captures after the rotation
    // window: pre-rotation traffic never used it.
    let rotated = fake_upstream
        .captures()
        .iter()
        .skip(captures_before)
        .any(|capture| {
            capture
                .authorization
                .as_deref()
                .is_some_and(|value| value.contains(ROTATED_SECRET))
        });
    assert!(rotated, "case=post-rotation-traffic-uses-new-key");
}

#[tokio::test]
async fn failed_sync_round_leaves_last_known_pool_serving() {
    // docs/specs/core/06-account-service.md pool-sync rule 1: a failed sync
    // round leaves the last-known pool in place; inference continues.
    let fake_upstream = MockUpstream::spawn_on(
        "127.0.0.1:0",
        vec![(UPSTREAM_SECRET.to_owned(), Behavior::Valid)],
    )
    .await;
    let account = FakeAccount::new();
    let account_url = account.clone().spawn().await;
    let edge = boot_remote(fake_upstream.url(), account_url.as_str()).await;
    let client = reqwest::Client::new();

    inference_until_served(&edge, TEST_TOKEN, &client).await;

    // Sync starts failing and the authoritative set rotates underneath —
    // neither may reach the proxy while rounds fail.
    account.fail_sync(true);
    account.set_authoritative(vec![]);

    // Several intervals pass with every round failing; inference must still
    // be served by the last-known pool.
    tokio::time::sleep(std::time::Duration::from_millis(2_500)).await;
    let body = inference_until_served(&edge, TEST_TOKEN, &client).await;
    assert!(
        body.contains("data:"),
        "case=last-known-pool-survives got={body}"
    );
}
