//! Integration tests for the forwarding lifecycle, named after the spec rules
//! they prove. All upstream I/O is scripted in-process fakes; storage is the
//! in-memory adapter; the clock is pinned.

mod fakes;

use std::sync::Arc;
use std::time::Duration;

use fakes::{FakeUpstream, NOW_MS, Script, TEST_TOKEN, fixed_clock, id_gen, seed_storage};
use ocp_edge_api::{
    DownstreamCredential, ErrorCode, InferenceExchange, InferenceHandler, InferenceRequest,
};
use ocp_edge_forward::Forwarder;
use ocp_kernel_accounts::UserId;
use ocp_kernel_keypool::{KeyId, KeyPool, SessionId};
use ocp_kernel_metering::UsageRecordId;
use ocp_kernel_metering::{Attribution, RequestTiming, UsageStatus, record_from_observation};
use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, UsageObservation};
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
    make_request_with_token(TEST_TOKEN, body, session)
}

fn make_request_with_token(token: &str, body: &[u8], session: Option<&str>) -> InferenceRequest {
    InferenceRequest::new(
        ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        body.to_vec(),
        DownstreamCredential::new(token.to_owned()),
        session.map(str::to_owned),
    )
    .expect("valid request")
}

fn chat_body() -> Vec<u8> {
    br#"{"model":"gpt-test","stream":true,"messages":[]}"#.to_vec()
}

fn nonstream_response() -> Vec<u8> {
    br#"{"object":"chat.completion","model":"gpt-test","usage":{"prompt_tokens":10,"completion_tokens":5,"opencode":{"cost":0.001,"billing_source":"go","allowance":0.000007}}}"#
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
async fn unauthenticated_unknown_token_rejected_without_upstream_call() {
    let upstream = FakeUpstream::new(vec![]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let request =
        make_request_with_token("ocp_zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz", &chat_body(), None);
    let error = service.open(request).await.err().expect("must reject");
    assert_eq!(error.code(), ErrorCode::UnauthenticatedError);
    assert_eq!(service.upstream().attempt_count(), 0, "no upstream call");
}

#[tokio::test]
async fn quota_exhausted_rejected_with_quota_error() {
    let upstream = FakeUpstream::new(vec![]);
    let storage = seed_storage(Some(0)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let error = service
        .open(make_request(&chat_body(), None))
        .await
        .err()
        .expect("zero limit exhausts immediately");
    assert_eq!(error.code(), ErrorCode::QuotaExceededError);
}

#[tokio::test]
async fn quota_counts_month_to_date_usage_records() {
    let upstream = FakeUpstream::new(vec![]);
    let storage = seed_storage(Some(100)).await;
    seed_usage_record(&storage, 60, 50, "0.00011").await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let error = service
        .open(make_request(&chat_body(), None))
        .await
        .err()
        .expect("110 of 100 micro-USD used must reject");
    assert_eq!(error.code(), ErrorCode::QuotaExceededError);
}

/// Seeds one usage record with the given tokens and dollar cost inside the
/// current quota month.
async fn seed_usage_record(storage: &InMemoryStorage, input: u64, output: u64, cost: &str) {
    let observation = UsageObservation::new(
        ProtocolFamily::OpenAiChatCompletions,
        Some("gpt-test".to_owned()),
        ObservedTokens::new(Some(input), Some(output), None, None, None),
        Some(ObservedCost::from_decimal_lexeme(cost.to_owned())),
        None,
        None,
    );
    let attribution = Attribution::new(
        UserId::new("user-1"),
        ocp_kernel_accounts::DownstreamKeyId::new("dk-1"),
        KeyId::new("key-a"),
        SessionId::new("seed"),
    );
    // NOW_MS falls inside the same UTC month the forwarder enforces against.
    let timing = RequestTiming::new(NOW_MS, None, 10);
    let record = record_from_observation(
        UsageRecordId::new("ur-seed"),
        &observation,
        attribution,
        timing,
        UsageStatus::Completed,
    )
    .expect("record builds");
    storage.append_usage(record).await.expect("seed usage");
}

#[tokio::test]
async fn happy_path_non_streaming_bytes_and_metered_record() {
    let body = nonstream_response();
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![body.clone()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("session-x")))
        .await
        .expect("opens");
    assert_eq!(exchange.head().status(), 200);
    let bytes = drain(&mut exchange).await;
    assert_eq!(bytes, body, "response forwards byte-identical");

    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "record appended"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    let record = &records[0];
    assert_eq!(record.input_tokens(), Some(10));
    assert_eq!(record.output_tokens(), Some(5));
    assert_eq!(
        record.cost().map(|c| c.value()),
        Some(1000),
        "0.001 USD in micro"
    );
    assert_eq!(record.allowance(), Some(7), "0.000007 USD in micro");
    assert_eq!(record.billing_source(), Some("go"));
    assert_eq!(record.status(), UsageStatus::Completed);
    assert_eq!(record.model(), Some("gpt-test"), "model from request body");
    assert_eq!(record.attribution().user_id().as_str(), "user-1");
    assert_eq!(record.attribution().upstream_key_id().as_str(), "key-a");
    assert_eq!(record.attribution().session_id().as_str(), "session-x");
}

#[tokio::test]
async fn streaming_events_forward_incrementally_and_meter() {
    // SSE bytes split at a non-event boundary prove partial-frame tolerance.
    let usage_event = concat!(
        "data: {\"id\":\"c1\",\"object\":\"chat.completion.chunk\",\"model\":\"gpt-test\",",
        "\"choices\":[],\"usage\":{\"prompt_tokens\":20,\"completion_tokens\":8,\"opencode\":{\"cost\":0.002}}}\n\n"
    );
    let chunk_a: Vec<u8> = b"data: {\"id\":\"c0\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\nda".to_vec();
    let chunk_b: Vec<u8> = format!("ta: [done-part]\n\n{usage_event}data: [DONE]\n\n").into_bytes();
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("text/event-stream"),
        chunks: vec![chunk_a.clone(), chunk_b.clone()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("session-sse")))
        .await
        .expect("opens");

    let first = exchange
        .next_chunk()
        .await
        .expect("read")
        .expect("first chunk");
    assert_eq!(
        first, chunk_a,
        "first upstream chunk forwarded before the rest is read"
    );
    let mut bytes = first;
    while let Some(chunk) = exchange.next_chunk().await.expect("read") {
        bytes.extend_from_slice(&chunk);
    }
    let mut expected = chunk_a.clone();
    expected.extend_from_slice(&chunk_b);
    assert_eq!(bytes, expected, "stream forwards byte-identical");

    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "record appended"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert_eq!(
        records[0].input_tokens(),
        Some(20),
        "usage extracted from final chunk event"
    );
    assert_eq!(records[0].cost().map(|c| c.value()), Some(2000));
}

#[tokio::test]
async fn failover_before_first_byte_is_transparent() {
    let upstream = FakeUpstream::new(vec![
        Script::OpenError(ocp_upstream_contract::UpstreamError::RateLimited),
        Script::Respond {
            status: 200,
            content_type: Some("application/json"),
            chunks: vec![nonstream_response()],
            terminal_error: None,
        },
    ]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("sticky-1")))
        .await
        .expect("failover succeeds");
    let bytes = drain(&mut exchange).await;
    assert_eq!(bytes, nonstream_response(), "downstream sees only success");
    let secrets = service.upstream().attempt_secrets();
    assert_eq!(
        secrets,
        vec!["oc_sk_aaa", "oc_sk_bbb"],
        "key-a tried, then key-b"
    );
}

#[tokio::test]
async fn no_failover_after_bytes_sent() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![b"partial".to_vec()],
        terminal_error: Some(ocp_upstream_contract::UpstreamError::Unreachable),
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("sticky-mid")))
        .await
        .expect("opens");
    let first = exchange.next_chunk().await.expect("read");
    assert_eq!(
        first,
        Some(b"partial".to_vec()),
        "partial bytes arrive exactly once"
    );
    let end = exchange.next_chunk().await;
    assert!(
        end.is_err(),
        "mid-stream failure surfaces as a stream error, never silent truncation"
    );
    assert_eq!(
        service.upstream().attempt_count(),
        1,
        "no retry after bytes sent"
    );
    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "failed record appended"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert_eq!(records[0].status(), UsageStatus::Failed);
}

#[tokio::test]
async fn downstream_disconnect_aborts_upstream_exchange() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("text/event-stream"),
        chunks: vec![b"data: one\n\n".to_vec(), b"data: two\n\n".to_vec()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("sticky-cancel")))
        .await
        .expect("opens");
    let _first = exchange.next_chunk().await.expect("read");
    let state = service.upstream().last_exchange_state();
    drop(exchange);
    assert!(
        state.lock().expect("lock").dropped,
        "upstream exchange dropped with the downstream one"
    );
    assert!(
        await_record_count(&storage, "user-1", 1).await,
        "incomplete record appended"
    );
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .expect("usage");
    assert_eq!(records[0].status(), UsageStatus::Incomplete);
}

#[tokio::test]
async fn explicit_cancel_cancels_upstream() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("text/event-stream"),
        chunks: vec![b"data: one\n\n".to_vec()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("sticky-cancel-2")))
        .await
        .expect("opens");
    let _first = exchange.next_chunk().await.expect("read");
    let state = service.upstream().last_exchange_state();
    exchange.cancel().await.expect("cancel");
    assert!(
        state.lock().expect("lock").cancelled,
        "upstream exchange cancelled"
    );
}

#[tokio::test]
async fn sticky_session_reuses_same_key() {
    let respond = || Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![nonstream_response()],
        terminal_error: None,
    };
    let upstream = FakeUpstream::new(vec![respond(), respond(), respond()]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));

    for _ in 0..2 {
        let mut exchange = service
            .open(make_request(&chat_body(), Some("same-session")))
            .await
            .expect("opens");
        drain(&mut exchange).await;
    }
    let mut other = service
        .open(make_request(&chat_body(), Some("other-session")))
        .await
        .expect("opens");
    drain(&mut other).await;

    let secrets = service.upstream().attempt_secrets();
    assert_eq!(secrets[0], secrets[1], "same session sticks to its key");
    assert_ne!(
        secrets[0], secrets[2],
        "a new session round-robins to the other key"
    );
    let sessions = service.upstream().attempt_sessions();
    assert_eq!(sessions[0], "same-session", "session id forwarded upstream");
}

#[tokio::test]
async fn pool_exhausted_when_every_key_fails() {
    let upstream = FakeUpstream::new(vec![
        Script::OpenError(ocp_upstream_contract::UpstreamError::Unreachable),
        Script::OpenError(ocp_upstream_contract::UpstreamError::Unreachable),
        Script::OpenError(ocp_upstream_contract::UpstreamError::Unreachable),
    ]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let error = service
        .open(make_request(&chat_body(), Some("exhausted")))
        .await
        .err()
        .expect("network failure on every key rejects");
    assert_eq!(error.code(), ErrorCode::UpstreamUnreachableError);
}

#[tokio::test]
async fn include_usage_injected_for_chat_completions() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![nonstream_response()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let body = br#"{"model":"gpt-test","stream":true}"#.to_vec();
    let mut exchange = service
        .open(make_request(&body, None))
        .await
        .expect("opens");
    drain(&mut exchange).await;
    let bodies = service.upstream().attempt_bodies();
    let sent: serde_json::Value = serde_json::from_slice(&bodies[0]).expect("json body");
    assert_eq!(
        sent.get("stream_options")
            .and_then(|so| so.get("include_usage"))
            .and_then(serde_json::Value::as_bool),
        Some(true),
        "stream_options.include_usage injected upstream"
    );
    assert!(sent.get("model").is_some(), "other body fields preserved");
}

#[tokio::test]
async fn trace_capture_follows_upstream_key_sync_flag() {
    use ocp_edge_forward::TracePayload;
    use ocp_internal_api::{AuthoritativeKeyWire, KeyMaterial};
    use std::sync::Mutex;

    let captured: Arc<Mutex<Vec<TracePayload>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_sink = Arc::clone(&captured);
    let sink: ocp_edge_forward::UsageSink = Arc::new(move |_record, trace| {
        captured_sink.lock().expect("lock").push(trace);
    });

    let storage = seed_storage(Some(1_000_000)).await;
    let upstream = FakeUpstream::new(vec![
        Script::Respond {
            status: 200,
            content_type: Some("application/json"),
            chunks: vec![nonstream_response()],
            terminal_error: None,
        },
        Script::Respond {
            status: 200,
            content_type: Some("application/json"),
            chunks: vec![nonstream_response()],
            terminal_error: None,
        },
    ]);
    let service = Forwarder::new(
        upstream,
        ocp_edge_forward::LocalValidate::new(Arc::clone(&storage)),
        ocp_edge_forward::StorageKeyMaterial::new(Arc::clone(&storage)),
        KeyPool::new(vec![KeyId::new("key-a")]),
        rewrite_config(),
        fakes::test_usage_extension(),
        fixed_clock(),
        id_gen(),
        sink,
    );

    // 1. Default: trace disabled everywhere -> None for both request and response bodies.
    let mut ex1 = service
        .open(make_request(&chat_body(), Some("trace-off")))
        .await
        .expect("opens");
    drain(&mut ex1).await;

    // 2. Sync upstream key with trace_enabled = true -> Some(request_body) and Some(response_body).
    service.apply_pool_sync(
        &[AuthoritativeKeyWire::new(
            "key-a".to_owned(),
            KeyMaterial::new("sk-a".to_owned()),
            true,
            None,
        )
        .with_trace_enabled(true)],
        NOW_MS / 1000,
    );
    let mut ex2 = service
        .open(make_request(&chat_body(), Some("trace-on")))
        .await
        .expect("opens");
    drain(&mut ex2).await;

    let seen = captured.lock().expect("lock");
    assert_eq!(seen.len(), 2);
    assert_eq!(
        seen[0],
        TracePayload {
            request_body: None,
            response_body: None,
        },
        "case=trace-disabled-captures-none"
    );
    assert_eq!(
        seen[1].request_body.as_deref(),
        Some(std::str::from_utf8(&chat_body()).expect("utf8")),
        "case=upstream-key-trace-enabled-captures-request-body"
    );
    assert_eq!(
        seen[1].response_body.as_deref(),
        Some(std::str::from_utf8(&nonstream_response()).expect("utf8")),
        "case=upstream-key-trace-enabled-captures-response-body"
    );
}
