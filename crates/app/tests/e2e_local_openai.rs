//! local-openai provider end-to-end proof through the remote proxy
//! composition: Anthropic/Responses translation, credential hygiene,
//! slash-bearing alias targets, alias-only catalog entries, and meterless usage all
//! cross real pool sync — no test shortcuts the sync wire.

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
use ocp_mock_local_openai::{
    Behavior, CACHE_READ_TOKENS, INPUT_TOKENS, MockLocalOpenAi, OUTPUT_TOKENS, REASONING_TOKENS,
};

const SERVICE_TOKEN: &str = "0123456789abcdef0123456789abcdef";
const LOCAL_SECRET: &str = "local-placeholder-material";
const TEST_TOKEN: &str = "ocp_localvalidatetoken000000000001";
const ALIAS: &str = "local-model";
const UPSTREAM_MODEL: &str = "meta-models/Muse-Glimmer-1.5-30B-NVFP4";

#[derive(Clone)]
struct FakeAccount {
    authoritative: Arc<Mutex<Vec<AuthoritativeKeyWire>>>,
    report_records: Arc<Mutex<Vec<serde_json::Value>>>,
    sync_requests: Arc<Mutex<Vec<serde_json::Value>>>,
}

impl FakeAccount {
    fn new(key: AuthoritativeKeyWire) -> Self {
        Self {
            authoritative: Arc::new(Mutex::new(vec![key])),
            report_records: Arc::new(Mutex::new(Vec::new())),
            sync_requests: Arc::new(Mutex::new(Vec::new())),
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
    Json(PoolSyncResponse::new(keys).with_aliases(test_aliases())).into_response()
}

/// Public alias distributed by the fake console. Its slash-bearing target
/// proves target tuples need no escaping once client provider-prefix routing
/// is removed.
fn test_aliases() -> Vec<AliasWire> {
    vec![AliasWire::new(
        ALIAS,
        vec![AliasTargetWire::new("local-openai", UPSTREAM_MODEL, 100)],
    )]
}

fn local_key(mock_url: &str) -> AuthoritativeKeyWire {
    let config = serde_json::json!({"base_url": mock_url}).to_string();
    AuthoritativeKeyWire::new(
        "local-key-1".to_owned(),
        KeyMaterial::new(LOCAL_SECRET.to_owned()),
        true,
        None,
    )
    .with_provider("local-openai".to_owned())
    .with_config_json(Some(config))
}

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

async fn inference(
    edge: &str,
    client: &reqwest::Client,
    path: &str,
    body: String,
) -> reqwest::Response {
    client
        .post(format!("{edge}{path}"))
        .header("authorization", format!("Bearer {TEST_TOKEN}"))
        .header("content-type", "application/json")
        .header("x-opencode-session", "downstream-session-must-not-forward")
        .header("x-api-key", "downstream-api-key-must-not-forward")
        .body(body)
        .send()
        .await
        .expect("inference response")
}

fn anthropic_body(stream: bool) -> String {
    format!(
        r#"{{"model":"{ALIAS}","max_tokens":100,"stream":{stream},"stop_sequences":["</block>"],"messages":[{{"role":"user","content":"hi"}}]}}"#
    )
}

fn responses_body(stream: bool) -> String {
    format!(r#"{{"model":"{ALIAS}","stream":{stream},"input":"hi","max_output_tokens":100}}"#)
}

async fn inference_until_served(
    edge: &str,
    client: &reqwest::Client,
    path: &str,
    body: String,
) -> String {
    for _ in 0..40 {
        let response = inference(edge, client, path, body.clone()).await;
        if response.status() == 200 {
            return response.text().await.expect("response body");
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
    mock: MockLocalOpenAi,
    account: FakeAccount,
    client: reqwest::Client,
}

async fn boot() -> Rig {
    let mock = MockLocalOpenAi::spawn_on("127.0.0.1:0").await;
    let account = FakeAccount::new(local_key(mock.url()));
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
async fn anthropic_stream_translates_end_to_end_and_hygiene_holds() {
    let rig = boot().await;
    let body = inference_until_served(
        &rig.edge,
        &rig.client,
        "/anthropic/v1/messages",
        anthropic_body(true),
    )
    .await;
    assert!(
        body.contains("event: message_start"),
        "case=anthropic stream"
    );
    assert!(body.contains("thinking_delta"));
    assert!(body.contains("text_delta"));
    assert!(body.contains("event: message_delta"));
    assert!(body.contains("event: message_stop"));
    assert!(
        !body.contains("data: [DONE]"),
        "case=chat sentinel never leaks"
    );

    let captures = rig.mock.captures();
    let capture = captures
        .iter()
        .find(|capture| capture.path == "/v1/chat/completions")
        .expect("translated inference reached native upstream path");
    assert!(
        capture.authorization.is_none(),
        "case=no credential crosses unauthenticated upstream"
    );
    assert!(capture.header("x-api-key").is_none());
    assert!(capture.header("x-opencode-session").is_none());
    let upstream: serde_json::Value = serde_json::from_slice(&capture.body).expect("json");
    assert_eq!(
        upstream["model"], "meta-models/Muse-Glimmer-1.5-30B-NVFP4",
        "case=slash-bearing alias target reaches upstream intact"
    );
    assert_eq!(upstream["stream_options"]["include_usage"], true);
    assert_eq!(upstream["messages"][0]["content"], "hi");
    assert_eq!(upstream["stop"][0], "</block>");
    assert!(upstream.get("stop_sequences").is_none());
}

#[tokio::test]
async fn native_chat_completions_stays_byte_level_pass_through() {
    let rig = boot().await;
    let body = inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/chat/completions",
        format!(
            r#"{{"model":"{ALIAS}","stream":true,"messages":[{{"role":"user","content":"hi"}}]}}"#
        ),
    )
    .await;
    assert!(
        body.contains(r#""object":"chat.completion.chunk""#),
        "case=native chat chunk shape passes through"
    );
    assert!(
        body.contains("data: [DONE]"),
        "case=native sentinel preserved"
    );
    assert!(
        !body.contains("event: response.created") && !body.contains("event: message_start"),
        "case=native path never translates"
    );

    let found = eventually(|| async {
        rig.account
            .report_records
            .lock()
            .expect("records")
            .iter()
            .any(|record| {
                record["protocol"] == "chat-completions"
                    && record["input_tokens"] == serde_json::json!(INPUT_TOKENS)
                    && record["output_tokens"] == serde_json::json!(OUTPUT_TOKENS)
            })
    })
    .await;
    assert!(found, "case=native usage chunk meters");
}

#[tokio::test]
async fn responses_stream_translates_lifecycle_and_meters_usage() {
    let rig = boot().await;
    let body = inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/responses",
        responses_body(true),
    )
    .await;
    assert!(body.contains("event: response.created"));
    assert!(body.contains("event: response.output_item.added"));
    assert!(body.contains("response.reasoning_summary_text.delta"));
    assert!(body.contains("event: response.output_text.delta"));
    assert!(body.contains("event: response.completed"));

    let found = eventually(|| async {
        rig.account
            .report_records
            .lock()
            .expect("records")
            .iter()
            .any(|record| {
                record["protocol"] == "responses"
                    && record["input_tokens"] == serde_json::json!(INPUT_TOKENS)
                    && record["output_tokens"] == serde_json::json!(OUTPUT_TOKENS)
                    && record["cache_read_tokens"] == serde_json::json!(CACHE_READ_TOKENS)
                    && record["reasoning_tokens"] == serde_json::json!(REASONING_TOKENS)
            })
    })
    .await;
    let records = rig.account.report_records.lock().expect("records").clone();
    assert!(
        found,
        "case=translated terminal usage metered got={records:?}"
    );
}

#[tokio::test]
async fn nonstream_anthropic_response_translates_and_meters() {
    let rig = boot().await;
    let body = inference_until_served(
        &rig.edge,
        &rig.client,
        "/anthropic/v1/messages",
        anthropic_body(false),
    )
    .await;
    let response: serde_json::Value = serde_json::from_str(&body).expect("anthropic json");
    assert_eq!(response["type"], "message");
    assert_eq!(response["content"][0]["type"], "thinking");
    assert_eq!(response["content"][0]["thinking"], "thinking");
    assert_eq!(response["content"][1]["text"], "hello");
    assert_eq!(response["usage"]["output_tokens"], OUTPUT_TOKENS);

    let found = eventually(|| async {
        rig.account
            .report_records
            .lock()
            .expect("records")
            .iter()
            .any(|record| {
                record["protocol"] == "messages"
                    && record["input_tokens"] == serde_json::json!(INPUT_TOKENS - CACHE_READ_TOKENS)
                    && record["cache_read_tokens"] == serde_json::json!(CACHE_READ_TOKENS)
            })
    })
    .await;
    assert!(found, "case=anthropic cache split metered");
}

#[tokio::test]
async fn injected_upstream_failure_surfaces_as_terminal_failure() {
    let rig = boot().await;
    inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/responses",
        responses_body(true),
    )
    .await;

    rig.mock.set_behavior(Behavior::Always500);
    let response = inference(
        &rig.edge,
        &rig.client,
        "/openai/v1/responses",
        responses_body(true),
    )
    .await;
    assert_eq!(
        response.status(),
        502,
        "case=single-key terminal upstream failure surfaces as the synthesized 502"
    );
}

#[tokio::test]
async fn catalog_lists_only_the_operator_alias_while_provider_catalog_stays_internal() {
    let rig = boot().await;
    inference_until_served(
        &rig.edge,
        &rig.client,
        "/openai/v1/responses",
        responses_body(true),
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
    assert_eq!(ids, vec![ALIAS], "case=only alias listed");
    assert!(
        entries.iter().all(|entry| entry["owned_by"] == "alias"),
        "case=entry is alias-owned got={entries:?}"
    );

    let found = eventually(|| async {
        rig.account
            .sync_requests
            .lock()
            .expect("syncs")
            .iter()
            .any(|sync| {
                sync["keys"].as_array().is_some_and(|keys| {
                    keys.iter().any(|key| {
                        key["models"].as_array().is_some_and(|models| {
                            models.iter().any(|model| {
                                model["id"] == UPSTREAM_MODEL
                                    && model.get("pricing").is_none_or(|p| p.is_null())
                            })
                        })
                    })
                })
            })
    })
    .await;
    assert!(found, "case=provider catalog still rides sync internally");
}
