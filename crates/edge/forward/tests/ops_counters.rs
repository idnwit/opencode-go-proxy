//! Integration tests for the per-key ops counters of
//! docs/specs/core/04-metering.md "Attempt-level ops metering", driven
//! through the real forwarding lifecycle with scripted in-process upstreams.

mod fakes;

use std::sync::Arc;

use fakes::{FakeUpstream, Script, TEST_TOKEN, fixed_clock, id_gen, seed_storage};
use ocp_edge_api::{DownstreamCredential, InferenceExchange, InferenceHandler, InferenceRequest};
use ocp_edge_forward::{Forwarder, OpsSnapshot};
use ocp_kernel_keypool::{KeyId, KeyPool};
use ocp_pipeline_core::ProtocolFamily;
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::UpstreamError;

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
    br#"{"object":"chat.completion","model":"gpt-test","usage":{"prompt_tokens":10,"completion_tokens":5}}"#
        .to_vec()
}

fn key_snapshot<'a>(
    snapshot: &'a OpsSnapshot,
    key: &str,
) -> Option<&'a ocp_edge_forward::KeyOpsSnapshot> {
    snapshot
        .keys
        .iter()
        .find(|(id, _)| id == key)
        .map(|(_, ops)| ops)
}

async fn drain(exchange: &mut ocp_edge_forward::ForwardExchange<fakes::FakeExchange>) {
    while exchange.next_chunk().await.expect("chunk read").is_some() {}
}

#[tokio::test]
async fn failover_chain_counts_attempt_error_event_and_terminal_served() {
    let upstream = FakeUpstream::new(vec![
        Script::OpenError(UpstreamError::RateLimited),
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
        .open(make_request(&chat_body(), Some("ops-chain")))
        .await
        .expect("failover succeeds");
    drain(&mut exchange).await;

    let snapshot = service.ops_snapshot();
    assert!(!snapshot.boot_id.is_empty(), "case=boot-id-present");
    let key_a = key_snapshot(&snapshot, "key-a").expect("key-a counted");
    assert_eq!(
        key_a.errors,
        vec![(ocp_edge_forward::ErrorClass::RateLimited, 1)],
        "case=attempt-error"
    );
    assert_eq!(
        key_a.failovers,
        vec![(ocp_edge_forward::FailoverReason::RateLimited, 1)],
        "case=failover-event"
    );
    assert!(key_a.served.is_empty(), "case=failed-attempt-never-served");

    let key_b = key_snapshot(&snapshot, "key-b").expect("key-b counted");
    assert_eq!(
        key_b.served,
        vec![("gpt-test".to_owned(), "completed", 1)],
        "case=terminal-served"
    );
    assert!(key_b.errors.is_empty(), "case=serving-key-no-errors");
    assert_eq!(key_b.ttft_ms.len(), 1, "case=ttft-observed");
    assert_eq!(key_b.generation_ms.len(), 1, "case=generation-observed");
    let (_, counts) = &key_b.ttft_ms[0];
    assert_eq!(counts[0], 1, "case=ttft-in-first-bucket-fixed-clock");
}

#[tokio::test]
async fn terminal_failure_counts_error_for_every_attempted_key() {
    let upstream = FakeUpstream::new(vec![
        Script::OpenError(UpstreamError::Unreachable),
        Script::OpenError(UpstreamError::Unreachable),
        Script::OpenError(UpstreamError::Unreachable),
    ]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let result = service
        .open(make_request(&chat_body(), Some("ops-term")))
        .await;
    assert!(result.is_err(), "case=network-terminal-failure");

    let snapshot = service.ops_snapshot();
    let total_network: u64 = snapshot
        .keys
        .iter()
        .flat_map(|(_, ops)| ops.errors.iter())
        .filter(|(class, _)| *class == ocp_edge_forward::ErrorClass::Network)
        .map(|(_, count)| *count)
        .sum();
    assert!(
        total_network >= 2,
        "case=every-attempt-counted got={total_network}"
    );
    // Exactly one failover event: the chain moved key-a -> key-b once; the
    // second failure exhausted the pool without a further failover.
    let total_failovers: u64 = snapshot
        .keys
        .iter()
        .flat_map(|(_, ops)| ops.failovers.iter())
        .map(|(_, count)| *count)
        .sum();
    assert_eq!(total_failovers, 1, "case=one-actual-failover");
    // The terminal key serves exactly one failed outcome.
    let total_failed: u64 = snapshot
        .keys
        .iter()
        .flat_map(|(_, ops)| ops.served.iter())
        .filter(|(_, status, _)| *status == "failed")
        .map(|(_, _, count)| *count)
        .sum();
    assert_eq!(total_failed, 1, "case=one-failed-terminal");
}

#[tokio::test]
async fn passthrough_4xx_counts_upstream_4xx_error() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 422,
        content_type: Some("application/json"),
        chunks: vec![br#"{"error":"bad"}"#.to_vec()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("ops-4xx")))
        .await
        .expect("4xx passes through live");
    drain(&mut exchange).await;

    let snapshot = service.ops_snapshot();
    let key_a = key_snapshot(&snapshot, "key-a").expect("key-a counted");
    assert_eq!(
        key_a.errors,
        vec![(ocp_edge_forward::ErrorClass::Upstream4xx, 1)],
        "case=upstream-4xx"
    );
}

#[tokio::test]
async fn client_abort_counts_incomplete_stream() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("text/event-stream"),
        chunks: vec![b"data: partial\n\n".to_vec(), b"data: more\n\n".to_vec()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    {
        let mut exchange = service
            .open(make_request(&chat_body(), Some("ops-abort")))
            .await
            .expect("stream opens");
        let _first = exchange.next_chunk().await;
        // Drop without cancel: downstream disconnected mid-stream.
    }
    let snapshot = service.ops_snapshot();
    let key_a = key_snapshot(&snapshot, "key-a").expect("key-a counted");
    assert_eq!(
        key_a.errors,
        vec![(ocp_edge_forward::ErrorClass::ClientAbort, 1)],
        "case=client-abort"
    );
    assert_eq!(
        key_a.served,
        vec![("gpt-test".to_owned(), "incomplete", 1)],
        "case=incomplete-served"
    );
}

#[tokio::test]
async fn pool_sync_report_embeds_ops_payload() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![nonstream_response()],
        terminal_error: None,
    }]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    let mut exchange = service
        .open(make_request(&chat_body(), Some("ops-sync")))
        .await
        .expect("opens");
    drain(&mut exchange).await;

    let report = service.pool_sync_report(1_769_000_000);
    let ops = report.ops().expect("ops payload rides pool sync");
    assert_eq!(
        ops.boot_id(),
        service.ops_counters().boot_id(),
        "case=boot-id-match"
    );
    assert!(!ops.bounds_ms().is_empty(), "case=bounds-present");
    let key_a = ops
        .keys()
        .iter()
        .find(|k| k.key_id() == "key-a")
        .expect("key-a in wire");
    assert_eq!(key_a.served().len(), 1, "case=wire-served");
    assert_eq!(key_a.served()[0].count(), 1, "case=wire-served-count");
    assert_eq!(key_a.ttft_ms().len(), 1, "case=wire-ttft");
    // The wire round-trips through JSON unchanged.
    let json = serde_json::to_string(&report).unwrap();
    let back: ocp_internal_api::PoolSyncRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(
        back.ops().map(|o| o.boot_id().to_owned()),
        Some(service.ops_counters().boot_id().to_owned()),
        "case=wire-round-trip"
    );
}

#[tokio::test]
async fn counters_accumulate_across_requests_within_one_boot() {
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
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    for session in ["ops-acc-1", "ops-acc-2"] {
        // Distinct sessions round-robin across keys; the total served count
        // across the pool must accumulate monotonically.
        let mut exchange = service
            .open(make_request(&chat_body(), Some(session)))
            .await
            .expect("opens");
        drain(&mut exchange).await;
    }
    let snapshot = service.ops_snapshot();
    let total_served: u64 = snapshot
        .keys
        .iter()
        .flat_map(|(_, ops)| ops.served.iter())
        .map(|(_, _, count)| *count)
        .sum();
    assert_eq!(total_served, 2, "case=cumulative-across-requests");
}
