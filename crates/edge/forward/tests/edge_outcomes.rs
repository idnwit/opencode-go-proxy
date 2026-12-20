//! Edge-outcome integration tests: terminal-path usage records, first-byte
//! timeout, header stripping, and synthesized failure shape. Fakes are shared
//! with `forwarding.rs` through the same in-process module.

mod fakes;

use std::sync::Arc;
use std::time::Duration;

use fakes::{FakeUpstream, Script, TEST_TOKEN, fixed_clock, id_gen, seed_storage};
use ocp_edge_api::{
    DownstreamCredential, ErrorCode, InferenceExchange, InferenceHandler, InferenceRequest,
};
use ocp_edge_forward::Forwarder;
use ocp_kernel_accounts::UserId;
use ocp_kernel_keypool::{KeyId, KeyPool};
use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_core::ProtocolFamily;
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_contract::UsageStore;
use ocp_storage_inmem::InMemoryStorage;

fn rewrite_config() -> IngressRewriteConfig {
    IngressRewriteConfig::new(String::new(), "opencode-go-proxy/0.1".to_owned(), true)
}

fn forwarder(
    upstream: FakeUpstream,
    storage: Arc<InMemoryStorage>,
) -> Forwarder<
    FakeUpstream,
    ocp_edge_forward::LocalValidate<InMemoryStorage>,
    ocp_edge_forward::StorageKeyMaterial<InMemoryStorage>,
> {
    let keypool = KeyPool::new(vec![KeyId::new("key-a"), KeyId::new("key-b")]);
    let sink = ocp_edge_forward::spawn_usage_sink(&storage);
    let validator = ocp_edge_forward::LocalValidate::new(Arc::clone(&storage));
    let key_material = ocp_edge_forward::StorageKeyMaterial::new(Arc::clone(&storage));
    Forwarder::new(
        upstream,
        validator,
        key_material,
        keypool,
        rewrite_config(),
        fakes::test_usage_extension(),
        fixed_clock(),
        id_gen(),
        sink,
    )
}

fn make_request(body: &[u8], session: Option<&str>) -> InferenceRequest {
    InferenceRequest::new(
        ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        body.to_vec(),
        DownstreamCredential::new(TEST_TOKEN.to_owned()),
        session.map(str::to_owned),
    )
    .expect("valid request")
}

fn chat_body() -> Vec<u8> {
    br#"{"model":"gpt-test","stream":true,"messages":[]}"#.to_vec()
}

fn nonstream_response() -> Vec<u8> {
    br#"{"object":"chat.completion","model":"gpt-test","usage":{"prompt_tokens":10,"completion_tokens":5,"opencode":{"cost":0.001,"billing_source":"go","allowance":7}}}"#
        .to_vec()
}

async fn drain(exchange: &mut ocp_edge_forward::ForwardExchange<fakes::FakeExchange>) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Some(chunk) = exchange.next_chunk().await.expect("chunk read") {
        bytes.extend_from_slice(&chunk);
    }
    bytes
}

/// Polls storage until one usage record exists or the deadline passes.
async fn await_record_count(storage: &InMemoryStorage, user: &str, count: usize) -> bool {
    let user = UserId::new(user);
    for _ in 0..100 {
        let records = storage.member_usage(&user, 100).await.expect("usage query");
        if records.len() >= count {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    false
}

#[tokio::test]
async fn cancelled_stream_records_observed_usage() {
    // Non-streaming body complete in the first chunk plus trailing bytes
    // never read: cancellation must flush the metering shadow, so the
    // incomplete record still carries the observed usage.
    let body = nonstream_response();
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![body, b"trailing-never-read".to_vec()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("cancel-usage")))
        .await
        .expect("opens");
    let _first = exchange.next_chunk().await.expect("read");
    exchange.cancel().await.expect("cancel");

    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "incomplete record appended"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert_eq!(records[0].status(), UsageStatus::Incomplete);
    assert_eq!(
        records[0].input_tokens(),
        Some(10),
        "usage observed before cancellation survives in the record"
    );
    assert_eq!(records[0].output_tokens(), Some(5));
}

#[tokio::test]
async fn dropped_stream_records_observed_usage() {
    // Same guarantee through the drop path: downstream disconnect mid-stream
    // flushes the shadow before the incomplete record is built.
    let body = nonstream_response();
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![body, b"trailing-never-read".to_vec()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("drop-usage")))
        .await
        .expect("opens");
    let _first = exchange.next_chunk().await.expect("read");
    drop(exchange);

    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "incomplete record appended"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert_eq!(records[0].status(), UsageStatus::Incomplete);
    assert_eq!(records[0].input_tokens(), Some(10));
}

#[tokio::test(start_paused = true)]
async fn stalled_upstream_times_out_and_fails_over() {
    // Both keys stall before the first byte; paused time makes the 30s
    // first-byte deadline fire immediately. Failover must trigger and the
    // terminal outcome is the network-exhaustion error.
    let upstream = FakeUpstream::new(vec![Script::Stall, Script::Stall]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let error = service
        .open(make_request(&chat_body(), Some("stalled")))
        .await
        .err()
        .expect("stalled upstreams must not hang forever");
    assert_eq!(error.code(), ErrorCode::UpstreamUnreachableError);
    assert!(
        service.upstream().attempt_count() >= 2,
        "failover triggered after the first stall timed out"
    );
}

#[tokio::test]
async fn anthropic_stream_records_request_model_and_usage() {
    // Anthropic-shaped SSE: `message_delta` carries terminal usage but no
    // model field anywhere, so the request model must flow into metering for
    // the record to be complete (docs/specs/core/04-metering.md).
    let events = concat!(
        "data: {\"type\":\"message_start\",\"message\":{\"id\":\"m1\",\"usage\":{\"input_tokens\":12}}}\n\n",
        "data: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"hi\"}}\n\n",
        "data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n\n",
        "data: {\"type\":\"message_stop\"}\n\n"
    );
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("text/event-stream"),
        chunks: vec![events.as_bytes().to_vec()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let request = InferenceRequest::new(
        ProtocolFamily::AnthropicMessages,
        "/anthropic/v1/messages".to_owned(),
        vec![],
        br#"{"model":"claude-test","stream":true,"max_tokens":64}"#.to_vec(),
        DownstreamCredential::new(TEST_TOKEN.to_owned()),
        Some("anthropic-session".to_owned()),
    )
    .expect("valid request");
    let mut exchange = service.open(request).await.expect("opens");
    let bytes = drain(&mut exchange).await;
    assert_eq!(bytes, events.as_bytes(), "stream forwards byte-identical");

    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "record appended"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert_eq!(records[0].status(), UsageStatus::Completed);
    assert_eq!(
        records[0].model(),
        Some("claude-test"),
        "request model recorded though the stream never carries one"
    );
    assert_eq!(records[0].output_tokens(), Some(7));
}

#[tokio::test]
async fn network_exhaustion_after_contact_records_failed_usage() {
    // Every key fails pre-first-byte with a network error after a connect
    // attempt: exactly one failed record is emitted even though no exchange
    // ever exists.
    let upstream = FakeUpstream::new(vec![
        Script::OpenError(ocp_upstream_contract::UpstreamError::Unreachable),
        Script::OpenError(ocp_upstream_contract::UpstreamError::Unreachable),
    ]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let error = service
        .open(make_request(&chat_body(), Some("net-exhausted")))
        .await
        .err()
        .expect("rejects");
    assert_eq!(error.code(), ErrorCode::UpstreamUnreachableError);
    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "contacted upstream failures still produce a failed record"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert_eq!(records[0].status(), UsageStatus::Failed);
    assert_eq!(records[0].model(), Some("gpt-test"));
}

#[tokio::test]
async fn pool_exhausted_before_contact_records_nothing() {
    // An empty pool fails selection before any upstream contact: no usage
    // record at all, because nothing meterable reached a provider.
    let upstream = FakeUpstream::new(vec![]);
    let storage = seed_storage(Some(1_000_000)).await;
    let sink = ocp_edge_forward::spawn_usage_sink(&storage);
    let service = Forwarder::new(
        upstream,
        ocp_edge_forward::LocalValidate::new(Arc::clone(&storage)),
        ocp_edge_forward::StorageKeyMaterial::new(Arc::clone(&storage)),
        KeyPool::new(vec![]),
        rewrite_config(),
        fakes::test_usage_extension(),
        fixed_clock(),
        id_gen(),
        sink,
    );
    let error = service
        .open(make_request(&chat_body(), Some("no-keys")))
        .await
        .err()
        .expect("empty pool rejects");
    assert_eq!(error.code(), ErrorCode::PoolExhaustedError);
    assert_eq!(service.upstream().attempt_count(), 0, "no upstream contact");
    // Give the fire-and-forget sink a chance to misbehave before asserting.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert!(
        records.is_empty(),
        "no upstream contact means no usage record"
    );
}

#[tokio::test]
async fn connection_nominated_headers_stripped_from_response() {
    // RFC 7230 §6.1: headers nominated by the upstream `Connection` header
    // are hop-by-hop and never cross into the downstream response head.
    let upstream = FakeUpstream::new(vec![Script::RespondWithHeaders {
        status: 200,
        headers: vec![
            ("content-type", "application/json"),
            ("connection", "x-hop-secret"),
            ("x-hop-secret", "must-not-forward"),
            ("keep-alive", "timeout=5"),
            ("te", "trailers"),
            ("x-end-to-end", "visible"),
        ],
        chunks: vec![nonstream_response()],
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("hop-strip")))
        .await
        .expect("opens");
    let names: Vec<String> = exchange
        .head()
        .headers()
        .iter()
        .map(|h| h.name().to_ascii_lowercase())
        .collect();
    for stripped in ["connection", "x-hop-secret", "keep-alive", "te"] {
        assert!(
            !names.contains(&stripped.to_owned()),
            "case={stripped} must be stripped, got {names:?}"
        );
    }
    assert!(
        names.contains(&"x-end-to-end".to_owned()),
        "end-to-end headers pass through, got {names:?}"
    );
    drain(&mut exchange).await;
}

#[tokio::test]
async fn synthesized_failure_head_carries_json_content_type() {
    // Terminal failover failures synthesize an upstream-shaped error body;
    // the head must declare it JSON.
    let upstream = FakeUpstream::new(vec![
        Script::OpenError(ocp_upstream_contract::UpstreamError::RateLimited),
        Script::OpenError(ocp_upstream_contract::UpstreamError::RateLimited),
    ]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("synth-fail")))
        .await
        .expect("rate limiting synthesizes a response, not an error");
    assert_eq!(exchange.head().status(), 429);
    let content_type = exchange
        .head()
        .headers()
        .iter()
        .find(|h| h.name().eq_ignore_ascii_case("content-type"))
        .map(|h| h.value().to_owned());
    assert_eq!(
        content_type.as_deref(),
        Some("application/json"),
        "synthesized failure head declares the JSON envelope"
    );
    drain(&mut exchange).await;
}
