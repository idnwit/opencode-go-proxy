//! Meter-push wiring tests: snapshots pushed into the forwarding pool gate
//! selection and surface in operator statuses, per
//! `docs/specs/core/02-key-pool.md` quota-awareness rules 2-3.

mod fakes;

use std::sync::Arc;

use fakes::{FakeUpstream, NOW_MS, Script, fixed_clock, id_gen, seed_storage};
use ocp_edge_api::{InferenceExchange, InferenceHandler};
use ocp_edge_forward::Forwarder;
use ocp_kernel_keypool::{KeyId, KeyPool, MeterSnapshot, MeterStatus, UpstreamMeters};
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_inmem::InMemoryStorage;

fn forwarder(
    upstream: FakeUpstream,
    storage: Arc<InMemoryStorage>,
) -> Forwarder<
    FakeUpstream,
    ocp_edge_forward::LocalValidate<InMemoryStorage>,
    ocp_edge_forward::StorageKeyMaterial<InMemoryStorage>,
> {
    let keypool = KeyPool::new(vec![KeyId::new("key-a"), KeyId::new("key-b")]);
    let sink = ocp_edge_forward::spawn_usage_sink!(storage);
    let validator = ocp_edge_forward::LocalValidate::new(Arc::clone(&storage));
    let key_material = ocp_edge_forward::StorageKeyMaterial::new(Arc::clone(&storage));
    Forwarder::new(
        upstream,
        validator,
        key_material,
        keypool,
        IngressRewriteConfig::new(String::new(), "opencode-go-proxy/0.1".to_owned(), true),
        fixed_clock(),
        id_gen(),
        sink,
    )
}

fn now_secs() -> u64 {
    NOW_MS / 1_000
}

fn rate_limited_meters() -> UpstreamMeters {
    UpstreamMeters::new(
        None,
        None,
        Some(MeterSnapshot::new(
            MeterStatus::RateLimited,
            100,
            now_secs() + 86_400,
            now_secs(),
        )),
    )
}

fn respond_ok() -> Script {
    Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![b"{}".to_vec()],
        terminal_error: None,
    }
}

fn chat_body() -> Vec<u8> {
    br#"{"model":"gpt-test","stream":true,"messages":[]}"#.to_vec()
}

fn request(session: &str) -> ocp_edge_api::InferenceRequest {
    ocp_edge_api::InferenceRequest::new(
        ocp_pipeline_core::ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        chat_body(),
        ocp_edge_api::DownstreamCredential::new(fakes::TEST_TOKEN.to_owned()),
        Some(session.to_owned()),
    )
    .expect("valid request")
}

#[tokio::test]
async fn pushed_rate_limited_meter_skips_key_for_new_sessions() {
    let upstream = FakeUpstream::new(vec![respond_ok()]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));

    // The post-poll push before any selection: key-a reports a rate-limited
    // monthly meter. The round-robin cursor starts at key-a, so an unmetered
    // pool would bind it — the skip is purely meter-driven.
    service.update_pool_meters(&KeyId::new("key-a"), rate_limited_meters());

    // The snapshot is operator-visible through runtime statuses — the same
    // read path the machine admin `/admin/pool` JSON serializes.
    let statuses = service.pool_statuses(now_secs());
    let key_a = statuses
        .iter()
        .find(|s| s.key_id().as_str() == "key-a")
        .expect("key-a status");
    assert_eq!(
        key_a.meters().monthly().map(|m| m.status()),
        Some(MeterStatus::RateLimited),
        "case=meter visible in pool status"
    );

    // A fresh session skips key-a despite the round-robin cursor.
    let mut exchange = service.open(request("s-metered")).await.expect("open");
    while exchange.next_chunk().await.expect("chunk").is_some() {}
    drop(exchange);
    assert_eq!(
        service.upstream().attempt_secrets(),
        vec!["oc_sk_bbb".to_owned()],
        "case=rate-limited key skipped for new session"
    );
}

#[tokio::test]
async fn meter_update_for_unknown_key_is_dropped_without_panicking() {
    let upstream = FakeUpstream::new(vec![respond_ok()]);
    let storage = seed_storage(Some(1_000_000)).await;
    let service = forwarder(upstream, Arc::clone(&storage));
    service.update_pool_meters(&KeyId::new("ghost"), rate_limited_meters());
    let statuses = service.pool_statuses(now_secs());
    assert!(
        statuses.iter().all(|s| s.meters().monthly().is_none()),
        "case=unknown key meters never apply"
    );
}
