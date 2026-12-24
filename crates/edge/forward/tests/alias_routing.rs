//! Alias resolution across the provider router and the forwarding service.
//!
//! Proves the `docs/specs/core/10-model-aliases.md` invariants that need the
//! full pipe: the alias never reaches upstream, quota validation and usage
//! records carry the resolved model id, and a session re-resolves when its
//! target's keys all cool down. Upstream is an in-process fake; storage is the
//! in-memory adapter; the clock is pinned.

mod fakes;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use fakes::{FakeUpstream, Script, TEST_TOKEN, fixed_clock, id_gen, seed_storage};
use ocp_edge_api::UsageSink;
use ocp_edge_api::{
    DownstreamCredential, ErrorCode, InferenceExchange, InferenceHandler, InferenceRequest,
};
use ocp_edge_forward::{
    Forwarder, LocalValidate, ProviderRouter, SharedAliases, StorageKeyMaterial,
};
use ocp_internal_api::{AliasTargetWire, AliasWire};
use ocp_kernel_accounts::UserId;
use ocp_kernel_keypool::{KeyId, KeyPool};
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy};
use ocp_pipeline_core::ProtocolFamily;
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_contract::{KeyPoolStore, QuotaStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::UpstreamError;

type TestForwarder =
    Forwarder<FakeUpstream, LocalValidate<InMemoryStorage>, StorageKeyMaterial<InMemoryStorage>>;

fn rewrite_config() -> IngressRewriteConfig {
    IngressRewriteConfig::new(String::new(), "opencode-go-proxy/0.1".to_owned(), true)
}

fn forwarder(
    upstream: FakeUpstream,
    storage: Arc<InMemoryStorage>,
    keys: &[&str],
) -> TestForwarder {
    let sink = ocp_edge_forward::spawn_usage_sink(&storage);
    forwarder_with_sink(upstream, storage, keys, sink)
}

fn forwarder_with_sink(
    upstream: FakeUpstream,
    storage: Arc<InMemoryStorage>,
    keys: &[&str],
    sink: UsageSink,
) -> TestForwarder {
    let keypool = KeyPool::new(keys.iter().map(|key| KeyId::new(*key)).collect());
    Forwarder::new(
        upstream,
        LocalValidate::new(Arc::clone(&storage)),
        StorageKeyMaterial::new(Arc::clone(&storage)),
        keypool,
        rewrite_config(),
        fakes::test_usage_extension(),
        fixed_clock(),
        id_gen(),
        sink,
    )
}

async fn seed_provider_key(storage: &InMemoryStorage, id: &str, provider: &str) {
    let key = StoredUpstreamKey::new(
        KeyId::new(id),
        UpstreamKeySecret::new(format!("oc_sk_{id}_material_0000")),
        true,
        1,
    )
    .with_provider(provider.to_owned());
    storage.upsert_upstream_key(&key).await.expect("seed key");
}

fn alias_request(model: &str, session: Option<&str>) -> InferenceRequest {
    InferenceRequest::new(
        ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        format!(r#"{{"model":"{model}","stream":false,"messages":[]}}"#).into_bytes(),
        DownstreamCredential::new(TEST_TOKEN.to_owned()),
        session.map(str::to_owned),
    )
    .expect("valid request")
}

fn successful_response() -> Vec<u8> {
    br#"{"object":"chat.completion","model":"upstream","usage":{"prompt_tokens":10,"completion_tokens":5}}"#
        .to_vec()
}

fn install_single_target(aliases: &SharedAliases, alias: &str, model: &str) {
    aliases.replace_all(&[AliasWire::new(
        alias,
        vec![AliasTargetWire::new("default", model, 100)],
    )]);
}

async fn drain<E: InferenceExchange>(exchange: &mut E) -> Vec<u8> {
    let mut bytes = Vec::new();
    while let Some(chunk) = exchange.next_chunk().await.expect("chunk read") {
        bytes.extend_from_slice(&chunk);
    }
    bytes
}

#[tokio::test]
async fn alias_never_reaches_upstream_and_usage_carries_resolved_model() {
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![successful_response()],
        terminal_error: None,
    }]);
    let probe = upstream.clone();
    let storage = seed_storage(Some(1_000_000)).await;
    let records = Arc::new(Mutex::new(Vec::<UsageRecord>::new()));
    let captured = Arc::clone(&records);
    let sink: UsageSink = Arc::new(move |record, _trace| {
        captured.lock().expect("records lock").push(record);
    });
    let service = forwarder_with_sink(upstream, Arc::clone(&storage), &["key-a"], sink);
    let aliases = SharedAliases::new();
    let router = ProviderRouter::new()
        .with_provider("default", Arc::new(service))
        .with_aliases(aliases.clone());
    install_single_target(&aliases, "friendly-alias", "resolved-model");

    let mut exchange = router
        .open(alias_request("friendly-alias", Some("session-1")))
        .await
        .expect("alias resolves");
    let _ = drain(&mut exchange).await;
    drop(exchange);

    let bodies = probe.attempt_bodies();
    assert_eq!(bodies.len(), 1, "case=one upstream attempt");
    let sent: serde_json::Value = serde_json::from_slice(&bodies[0]).expect("json body");
    assert_eq!(
        sent["model"], "resolved-model",
        "case=upstream sees the target model"
    );
    assert!(
        !String::from_utf8_lossy(&bodies[0]).contains("friendly-alias"),
        "case=alias never crosses the upstream boundary"
    );
    let records = records.lock().expect("records lock");
    assert!(
        records
            .iter()
            .any(|record| record.model() == Some("resolved-model")),
        "case=usage record carries the resolved model id"
    );
    assert!(
        records
            .iter()
            .all(|record| record.model() != Some("friendly-alias")),
        "case=usage never carries the alias"
    );
}

#[tokio::test]
async fn alias_resolution_drives_quota_with_resolved_model() {
    let upstream = FakeUpstream::new(vec![]);
    let probe = upstream.clone();
    let storage = seed_storage(None).await;
    let mut dimensions = BTreeMap::new();
    dimensions.insert(
        Dimension::CostModel(ModelId::new("resolved-model").unwrap()),
        QuotaBound::Finite(0),
    );
    storage
        .set_private_policy(
            &UserId::new("user-1"),
            Some(QuotaPolicy::from_dimensions(dimensions)),
        )
        .await
        .expect("seed model quota");
    let service = forwarder(upstream, Arc::clone(&storage), &["key-a"]);
    let aliases = SharedAliases::new();
    let router = ProviderRouter::new()
        .with_provider("default", Arc::new(service))
        .with_aliases(aliases.clone());
    install_single_target(&aliases, "friendly-alias", "resolved-model");

    let error = router
        .open(alias_request("friendly-alias", Some("session-1")))
        .await
        .err()
        .expect("per-model quota applies to the resolved id");
    assert_eq!(error.code(), ErrorCode::QuotaExceededError);
    assert_eq!(
        probe.attempt_count(),
        0,
        "case=quota rejects before any upstream call"
    );
}

#[tokio::test]
async fn session_re_resolves_when_its_target_keys_all_cool() {
    let storage = seed_storage(Some(1_000_000)).await;
    seed_provider_key(&storage, "key-a", "provider-a").await;
    seed_provider_key(&storage, "key-b", "provider-b").await;

    let upstream_a = FakeUpstream::new(vec![Script::OpenError(UpstreamError::RateLimited)]);
    let upstream_b = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some("application/json"),
        chunks: vec![successful_response()],
        terminal_error: None,
    }]);
    let probe_a = upstream_a.clone();
    let probe_b = upstream_b.clone();
    let forwarder_a = forwarder(upstream_a, Arc::clone(&storage), &["key-a"]);
    let forwarder_b = forwarder(upstream_b, Arc::clone(&storage), &["key-b"]);
    let aliases = SharedAliases::new();
    let router = ProviderRouter::new()
        .with_provider("provider-a", Arc::new(forwarder_a))
        .with_provider("provider-b", Arc::new(forwarder_b))
        .with_aliases(aliases.clone());
    // The alias starts with the heavy target only, so the first request
    // definitely selects provider-a.
    aliases.replace_all(&[AliasWire::new(
        "fast",
        vec![AliasTargetWire::new("provider-a", "model-a", 100)],
    )]);
    let session = "session-sticky";

    // First request sticks the session to provider-a, whose only key drinks a
    // 429 and enters cooldown. The terminal failure is a synthesized
    // downstream response, not an open error.
    let mut first = router
        .open(alias_request("fast", Some(session)))
        .await
        .expect("terminal failure still yields an exchange");
    assert_eq!(first.head().status(), 429, "case=synthesized rate limit");
    let _ = drain(&mut first).await;
    assert_eq!(probe_a.attempt_count(), 1, "case=first target attempted");

    // Adding the second target leaves provider-a unavailable, so the same
    // session re-resolves to provider-b; failover never crosses providers
    // inside one request, so this is a fresh routing decision.
    aliases.replace_all(&[AliasWire::new(
        "fast",
        vec![
            AliasTargetWire::new("provider-a", "model-a", 100),
            AliasTargetWire::new("provider-b", "model-b", 1),
        ],
    )]);
    let mut exchange = router
        .open(alias_request("fast", Some(session)))
        .await
        .expect("second target serves");
    let _ = drain(&mut exchange).await;
    assert_eq!(probe_b.attempt_count(), 1, "case=second target served");
    assert_eq!(probe_a.attempt_count(), 1, "case=first target not retried");
}

fn stop_request(stream: bool) -> InferenceRequest {
    InferenceRequest::new(
        ProtocolFamily::AnthropicMessages,
        "/anthropic/v1/messages".to_owned(),
        vec![],
        format!(
            r#"{{"model":"classifier","max_tokens":64,"stop_sequences":["</block>"],"stream":{stream},"messages":[]}}"#
        )
        .into_bytes(),
        DownstreamCredential::new(TEST_TOKEN.to_owned()),
        Some("session-1".to_owned()),
    )
    .expect("valid request")
}

const STOP_STREAM: &str = concat!(
    "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":11,\"output_tokens\":0}}}\n\n",
    "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"<block>no</bl\"}}\n\n",
    "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ock>LEAK\"}}\n\n",
    "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
    "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\",\"stop_sequence\":null},\"usage\":{\"input_tokens\":11,\"output_tokens\":7}}\n\n",
    "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n",
);
const STOP_BODY: &str = r#"{"type":"message","content":[{"type":"text","text":"<block>no</block>LEAK"}],"stop_reason":"end_turn","stop_sequence":null,"usage":{"input_tokens":11,"output_tokens":7}}"#;

/// Runs one stop-carrying request and returns the upstream request body, the
/// downstream bytes, and the metered `(input, output)` tokens.
async fn run_stop_exchange(
    native_stop: bool,
    stream: bool,
) -> (serde_json::Value, String, (Option<u64>, Option<u64>)) {
    let (content_type, payload) = if stream {
        ("text/event-stream", STOP_STREAM)
    } else {
        ("application/json", STOP_BODY)
    };
    let upstream = FakeUpstream::new(vec![Script::Respond {
        status: 200,
        content_type: Some(content_type),
        chunks: payload.as_bytes().chunks(37).map(<[u8]>::to_vec).collect(),
        terminal_error: None,
    }]);
    let probe = upstream.clone();
    let storage = seed_storage(Some(1_000_000)).await;
    let records = Arc::new(Mutex::new(Vec::<UsageRecord>::new()));
    let captured = Arc::clone(&records);
    let sink: UsageSink = Arc::new(move |record, _trace| {
        captured.lock().expect("records lock").push(record);
    });
    let service = forwarder_with_sink(upstream, Arc::clone(&storage), &["key-a"], sink);
    let aliases = SharedAliases::new();
    aliases.replace_all(&[AliasWire::new(
        "classifier",
        vec![AliasTargetWire::new("default", "m", 1).with_native_stop(native_stop)],
    )]);
    let router = ProviderRouter::new()
        .with_provider("default", Arc::new(service))
        .with_aliases(aliases);
    let mut exchange = router.open(stop_request(stream)).await.expect("opens");
    let downstream = String::from_utf8(drain(&mut exchange).await).expect("utf8");
    drop(exchange);
    let sent = serde_json::from_slice(&probe.attempt_bodies()[0]).expect("json");
    let records = records.lock().expect("records lock");
    assert_eq!(records.len(), 1, "case=one usage record");
    let tokens = (records[0].input_tokens(), records[0].output_tokens());
    (sent, downstream, tokens)
}

#[tokio::test]
async fn stop_emulation_truncates_without_changing_metered_usage() {
    for (stream, payload) in [(true, STOP_STREAM), (false, STOP_BODY)] {
        let (sent, native, native_tokens) = run_stop_exchange(true, stream).await;
        assert_eq!(
            sent["stop_sequences"][0], "</block>",
            "case=native forwards"
        );
        assert_eq!(native, payload, "case=native is byte-identical");
        assert_eq!(native_tokens, (Some(11), Some(7)));

        let (sent, emulated, tokens) = run_stop_exchange(false, stream).await;
        assert!(sent.get("stop_sequences").is_none(), "case=member removed");
        assert_eq!(sent["max_tokens"], 64, "case=other members kept");
        assert!(
            !emulated.contains("LEAK"),
            "case=text past the stop withheld"
        );
        assert!(emulated.contains("<block>no"), "case=text before kept");
        assert!(emulated.contains(r#""stop_reason":"stop_sequence""#));
        assert!(emulated.contains(r#""stop_sequence":"</block>""#));
        assert_eq!(
            tokens, native_tokens,
            "case=usage unchanged stream={stream}"
        );
    }
}
