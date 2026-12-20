//! End-to-end HTTP transport tests: real loopback TCP, real HTTP client,
//! scripted in-process upstream. No real provider network.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ocp_edge_forward::Forwarder;
use ocp_edge_http::{HttpConfig, inference_router};
use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, PlaintextToken, Role, TokenName, TokenStatus, UserId,
    hash_token,
};
use ocp_kernel_keypool::{KeyId, KeyPool};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_contract::{
    AccountStore, KeyPoolStore, QuotaStore, StoredUpstreamKey, UpstreamKeySecret,
};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

const TOKEN: &str = "ocp_tttttttttttttttttttttttttttttttt";
const NOW_MS: u64 = 1_769_000_000_000;

/// A fake exchange gated on a notify between chunks; drop is observable.
struct GatedExchange {
    chunks: VecDeque<Vec<u8>>,
    gate: Option<Arc<tokio::sync::Notify>>,
    dropped: Arc<Mutex<bool>>,
    reads: usize,
}

impl Drop for GatedExchange {
    fn drop(&mut self) {
        *self.dropped.lock().expect("lock") = true;
    }
}

impl UpstreamExchange for GatedExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        self.reads += 1;
        // The first chunk flows freely; the gate blocks the second read so
        // tests control mid-stream timing.
        if self.reads == 2
            && let Some(gate) = self.gate.take()
        {
            gate.notified().await;
        }
        Ok(self.chunks.pop_front())
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        Ok(())
    }
}

struct FakeUpstream {
    chunks: Vec<Vec<u8>>,
    gate: Option<Arc<tokio::sync::Notify>>,
    dropped: Arc<Mutex<bool>>,
    seen_headers: Arc<Mutex<Vec<Vec<String>>>>,
}

impl UpstreamClient for FakeUpstream {
    type Exchange = GatedExchange;

    async fn open_exchange(
        &self,
        request: UpstreamRequest,
        _credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        self.seen_headers.lock().expect("lock").push(
            request
                .headers()
                .iter()
                .map(|h| h.name().to_ascii_lowercase())
                .collect(),
        );
        let head = UpstreamResponseHead::new(
            200,
            vec![ocp_upstream_contract::UpstreamHeader::new(
                "content-type".to_owned(),
                "text/event-stream".to_owned(),
            )],
        );
        Ok((
            head,
            GatedExchange {
                chunks: self.chunks.clone().into(),
                gate: self.gate.clone(),
                dropped: Arc::clone(&self.dropped),
                reads: 0,
            },
        ))
    }

    async fn model_catalog(&self, _c: &UpstreamCredential) -> Result<ModelCatalog, UpstreamError> {
        Ok(ModelCatalog::from_bytes(b"{}".to_vec()))
    }

    async fn usage(&self, _c: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        Ok(UpstreamUsage::new(None, None, None))
    }
}

async fn seeded_storage(token_quota: Option<u64>) -> Arc<InMemoryStorage> {
    let storage = Arc::new(InMemoryStorage::new());
    let user = UserId::new("user-1");
    let member = Member::new(
        user.clone(),
        "clerk".to_owned(),
        "dev@example.com".to_owned(),
        "Dev".to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("member");
    storage.upsert_member(&member).await.expect("member");
    let plaintext = PlaintextToken::new(TOKEN).expect("token");
    let token = DownstreamToken::new(
        DownstreamKeyId::new("dk-1"),
        user.clone(),
        TokenName::new("t").expect("name"),
        hash_token(&plaintext),
        TokenStatus::Active,
        1,
        None,
    );
    storage.create_token(&token).await.expect("token");
    let key = StoredUpstreamKey::new(
        KeyId::new("key-a"),
        UpstreamKeySecret::new("oc_sk_aaa".to_owned()),
        true,
        1,
    );
    storage.upsert_upstream_key(&key).await.expect("key");
    if let Some(limit) = token_quota {
        let mut dimensions = std::collections::BTreeMap::new();
        dimensions.insert(Dimension::TokensTotal, QuotaBound::Finite(limit));
        storage
            .set_private_policy(&user, Some(QuotaPolicy::from_dimensions(dimensions)))
            .await
            .expect("policy");
    }
    storage
}

fn service(
    upstream: FakeUpstream,
    storage: Arc<InMemoryStorage>,
) -> Forwarder<
    FakeUpstream,
    ocp_edge_forward::LocalValidate<InMemoryStorage>,
    ocp_edge_forward::StorageKeyMaterial<InMemoryStorage>,
> {
    let sink = ocp_edge_forward::spawn_usage_sink(&storage);
    Forwarder::new(
        upstream,
        ocp_edge_forward::LocalValidate::new(Arc::clone(&storage)),
        ocp_edge_forward::StorageKeyMaterial::new(Arc::clone(&storage)),
        KeyPool::new(vec![KeyId::new("key-a")]),
        IngressRewriteConfig::new(String::new(), "opencode-go-proxy/0.1".to_owned(), true),
        None,
        Arc::new(|| NOW_MS),
        Arc::new(|| "ur-1".to_owned()),
        sink,
    )
}

/// Spawns the inference router on a loopback ephemeral port.
async fn spawn_server(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, router).await.expect("serve");
    });
    format!("http://{addr}")
}

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

fn chat_body() -> &'static [u8] {
    br#"{"model":"gpt-test","stream":true}"#
}

#[tokio::test]
async fn unknown_token_yields_401_envelope() {
    let storage = seeded_storage(Some(1_000)).await;
    let upstream = FakeUpstream {
        chunks: vec![],
        gate: None,
        dropped: Arc::new(Mutex::new(false)),
        seen_headers: Arc::new(Mutex::new(Vec::new())),
    };
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;

    let response = client()
        .post(format!("{url}/openai/v1/chat/completions"))
        .header(
            "authorization",
            "Bearer ocp_zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz",
        )
        .body(chat_body())
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), 401);
    let body: serde_json::Value = response.json().await.expect("json");
    assert_eq!(body["type"], "error");
    assert_eq!(body["error"]["type"], "UnauthenticatedError");
}

#[tokio::test]
async fn missing_token_yields_401_without_service() {
    let storage = seeded_storage(Some(1_000)).await;
    let upstream = FakeUpstream {
        chunks: vec![],
        gate: None,
        dropped: Arc::new(Mutex::new(false)),
        seen_headers: Arc::new(Mutex::new(Vec::new())),
    };
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;
    let response = client()
        .post(format!("{url}/openai/v1/chat/completions"))
        .body(chat_body())
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), 401);
    assert_eq!(
        response.json::<serde_json::Value>().await.expect("json")["error"]["type"],
        "UnauthenticatedError"
    );
}

#[tokio::test]
async fn anthropic_x_api_key_authenticates_and_never_crosses_upstream() {
    let storage = seeded_storage(Some(1_000)).await;
    let upstream = FakeUpstream {
        chunks: vec![],
        gate: None,
        dropped: Arc::new(Mutex::new(false)),
        seen_headers: Arc::new(Mutex::new(Vec::new())),
    };
    let seen_headers = Arc::clone(&upstream.seen_headers);
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;
    let response = client()
        .post(format!("{url}/anthropic/v1/messages?beta=true"))
        .header("x-api-key", TOKEN)
        .body(chat_body())
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), 200, "x-api-key authenticates");
    let names = seen_headers.lock().expect("headers").concat();
    assert!(!names.iter().any(|name| name == "x-api-key"));
    assert!(!names.iter().any(|name| name == "authorization"));

    let both = client()
        .post(format!("{url}/anthropic/v1/messages"))
        .header("authorization", "Bearer ocp_invalidinvalidinvalidinvalid")
        .header("x-api-key", TOKEN)
        .body(chat_body())
        .send()
        .await
        .expect("response");
    assert_eq!(both.status(), 401, "bearer wins when both exist");
}

#[tokio::test]
async fn quota_exhaustion_yields_429_envelope() {
    let storage = seeded_storage(Some(0)).await;
    let upstream = FakeUpstream {
        chunks: vec![],
        gate: None,
        dropped: Arc::new(Mutex::new(false)),
        seen_headers: Arc::new(Mutex::new(Vec::new())),
    };
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;
    let response = client()
        .post(format!("{url}/openai/v1/chat/completions"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(chat_body())
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), 429);
    assert_eq!(
        response.json::<serde_json::Value>().await.expect("json")["error"]["type"],
        "QuotaExceededError"
    );
}

#[tokio::test]
async fn streaming_events_arrive_incrementally() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let storage = seeded_storage(Some(1_000)).await;
    let upstream = FakeUpstream {
        chunks: vec![b"data: one\n\n".to_vec(), b"data: two\n\n".to_vec()],
        gate: Some(Arc::clone(&gate)),
        dropped: Arc::new(Mutex::new(false)),
        seen_headers: Arc::new(Mutex::new(Vec::new())),
    };
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;

    let mut response = client()
        .post(format!("{url}/openai/v1/chat/completions"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(chat_body())
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), 200);
    // The gate is never fired: the first chunk must arrive anyway, proving
    // no full-response buffering (spec streaming rule 1).
    let first = tokio::time::timeout(Duration::from_secs(2), response.chunk())
        .await
        .expect("first chunk arrives before upstream completes")
        .expect("chunk ok");
    assert_eq!(first.as_deref(), Some(b"data: one\n\n".as_slice()));
    gate.notify_one();
    let mut rest = Vec::new();
    while let Some(chunk) = response.chunk().await.expect("chunk") {
        rest.extend_from_slice(&chunk);
    }
    assert_eq!(rest, b"data: two\n\n", "remaining bytes byte-identical");
}

#[tokio::test]
async fn downstream_disconnect_aborts_upstream_exchange() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(Mutex::new(false));
    let storage = seeded_storage(Some(1_000)).await;
    let upstream = FakeUpstream {
        chunks: vec![b"data: one\n\n".to_vec(), b"data: two\n\n".to_vec()],
        gate: Some(Arc::clone(&gate)),
        dropped: Arc::clone(&dropped),
        seen_headers: Arc::new(Mutex::new(Vec::new())),
    };
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;

    let mut response = client()
        .post(format!("{url}/openai/v1/chat/completions"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .body(chat_body())
        .send()
        .await
        .expect("response");
    let _first = response.chunk().await.expect("chunk");
    drop(response);

    let mut observed = false;
    for _ in 0..100 {
        if *dropped.lock().expect("lock") {
            observed = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        observed,
        "upstream exchange dropped after downstream disconnect"
    );
}

#[tokio::test]
async fn anthropic_messages_route_exists() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let storage = seeded_storage(Some(1_000)).await;
    let upstream = FakeUpstream {
        chunks: vec![b"data: x\n\n".to_vec()],
        gate: Some(gate),
        dropped: Arc::new(Mutex::new(false)),
        seen_headers: Arc::new(Mutex::new(Vec::new())),
    };
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;
    let mut response = client()
        .post(format!("{url}/anthropic/v1/messages"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("x-opencode-session", "sess-1")
        .body(br#"{"model":"claude-test","stream":true}"#.to_vec())
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), 200);
    let first = response.chunk().await.expect("chunk");
    assert_eq!(first.as_deref(), Some(b"data: x\n\n".as_slice()));
}

#[tokio::test]
async fn server_config_validates_bind() {
    assert!(HttpConfig::new("127.0.0.1:8080").is_ok());
    assert!(HttpConfig::new("not-an-address").is_err());
}

#[tokio::test]
async fn connection_nominated_request_headers_never_reach_upstream() {
    // RFC 7230 §6.1: `Connection: x-custom-hop` nominates x-custom-hop as
    // hop-by-hop; neither may cross into the upstream request.
    let storage = seeded_storage(Some(1_000)).await;
    let seen = Arc::new(Mutex::new(Vec::new()));
    let upstream = FakeUpstream {
        chunks: vec![b"data: one\n\n".to_vec()],
        gate: None,
        dropped: Arc::new(Mutex::new(false)),
        seen_headers: Arc::clone(&seen),
    };
    let fwd = Arc::new(service(upstream, Arc::clone(&storage)));
    let url = spawn_server(inference_router(fwd)).await;

    let mut response = client()
        .post(format!("{url}/openai/v1/chat/completions"))
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("connection", "x-custom-hop")
        .header("x-custom-hop", "must-not-forward")
        .header("x-end-to-end", "visible")
        .body(chat_body())
        .send()
        .await
        .expect("response");
    assert_eq!(response.status(), 200);
    while response.chunk().await.expect("chunk").is_some() {}

    let names = &seen.lock().expect("lock")[0];
    for stripped in ["connection", "x-custom-hop", "keep-alive"] {
        assert!(
            !names.contains(&stripped.to_owned()),
            "case={stripped} must be stripped upstream, got {names:?}"
        );
    }
    assert!(
        names.contains(&"x-end-to-end".to_owned()),
        "end-to-end headers pass through, got {names:?}"
    );
}
