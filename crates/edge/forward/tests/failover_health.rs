//! Key-health bookkeeping of the failover loop: every observed failure reaches
//! the pool at the instant it happened, per `docs/specs/core/02-key-pool.md`
//! key states and failover rules 2-5.

mod fakes;

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use fakes::{FakeUpstream, NOW_MS, Script, TEST_TOKEN, id_gen, seed_storage};
use ocp_edge_api::{
    DownstreamCredential, InferenceExchange, InferenceHandler, InferenceRequest, ProxyError,
};
use ocp_edge_forward::{ForwardExchange, Forwarder, LocalValidate, StorageKeyMaterial};
use ocp_kernel_keypool::{DisableReason, KeyId, KeyLifecycle, KeyPool, KeyStatus};
use ocp_pipeline_core::ProtocolFamily;
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::UpstreamError;

const NOW_SECS: u64 = NOW_MS / 1_000;

type Service =
    Forwarder<FakeUpstream, LocalValidate<InMemoryStorage>, StorageKeyMaterial<InMemoryStorage>>;

/// Builds a forwarder over `keys` whose clock the returned handle drives.
async fn service(scripts: Vec<Script>, keys: &[&str]) -> (Arc<Service>, Arc<AtomicU64>) {
    let storage = seed_storage(Some(1_000_000)).await;
    let clock = Arc::new(AtomicU64::new(NOW_MS));
    let reading = Arc::clone(&clock);
    let service = Forwarder::new(
        FakeUpstream::new(scripts),
        LocalValidate::new(Arc::clone(&storage)),
        StorageKeyMaterial::new(Arc::clone(&storage)),
        KeyPool::new(keys.iter().map(|id| KeyId::new(*id)).collect()),
        IngressRewriteConfig::new(String::new(), "opencode-go-proxy/0.1".to_owned(), true),
        fakes::test_usage_extension(),
        Arc::new(move || reading.load(Ordering::SeqCst)),
        id_gen(),
        ocp_edge_forward::spawn_usage_sink(&storage),
    );
    if keys.contains(&"key-c") {
        let key = StoredUpstreamKey::new(
            KeyId::new("key-c"),
            UpstreamKeySecret::new("oc_sk_ccc".to_owned()),
            true,
            1,
        );
        storage.upsert_upstream_key(&key).await.expect("seed key-c");
    }
    (Arc::new(service), clock)
}

async fn open(service: &Service) -> Result<ForwardExchange<fakes::FakeExchange>, ProxyError> {
    let request = InferenceRequest::new(
        ProtocolFamily::OpenAiChatCompletions,
        "/openai/v1/chat/completions".to_owned(),
        vec![],
        br#"{"model":"gpt-test","stream":true,"messages":[]}"#.to_vec(),
        DownstreamCredential::new(TEST_TOKEN.to_owned()),
        Some("session".to_owned()),
    )
    .expect("valid request");
    service.open(request).await
}

fn status(service: &Service, key: &str) -> KeyStatus {
    service
        .pool_status(&KeyId::new(key), NOW_SECS)
        .expect("pooled key")
}

fn live(status: u16) -> Script {
    Script::Respond {
        status,
        content_type: Some("application/json"),
        chunks: vec![b"{}".to_vec()],
        terminal_error: None,
    }
}

fn unreachable() -> Script {
    Script::OpenError(UpstreamError::Unreachable)
}

#[tokio::test]
async fn cooldown_starts_when_the_failure_is_observed() {
    let scripts = vec![Script::OpenError(UpstreamError::RateLimited), live(200)];
    let (service, clock) = service(scripts, &["key-a", "key-b"]).await;
    // The first attempt takes 25 seconds before it fails.
    service.upstream().on_open(move |attempt| {
        if attempt == 1 {
            clock.fetch_add(25_000, Ordering::SeqCst);
        }
    });
    open(&service).await.expect("failover serves");
    assert_eq!(
        status(&service, "key-a").cooldown_until_unix(),
        Some(NOW_SECS + 25 + 300),
        "case=429-cooldown-from-failure-instant"
    );
}

#[tokio::test]
async fn invalid_credential_instant_is_the_failure_instant() {
    let scripts = vec![
        Script::OpenError(UpstreamError::InvalidCredential),
        live(200),
    ];
    let (service, clock) = service(scripts, &["key-a", "key-b"]).await;
    service.upstream().on_open(move |attempt| {
        if attempt == 1 {
            clock.fetch_add(25_000, Ordering::SeqCst);
        }
    });
    open(&service).await.expect("failover serves");
    assert_eq!(
        status(&service, "key-a").invalid_credential_observed_at_unix(),
        Some(NOW_SECS + 25),
        "case=observation-instant"
    );
}

#[tokio::test]
async fn final_attempt_adapter_failure_cools_the_key() {
    let scripts = vec![
        unreachable(),
        unreachable(),
        Script::OpenError(UpstreamError::RateLimited),
    ];
    let (service, _clock) = service(scripts, &["key-a", "key-b", "key-c"]).await;
    let exchange = open(&service).await.expect("synthesized response");
    assert_eq!(exchange.head().status(), 429, "case=response-unchanged");
    let last = status(&service, "key-c");
    assert_eq!(last.lifecycle(), KeyLifecycle::Cooldown, "case=lifecycle");
    assert_eq!(
        last.cooldown_until_unix(),
        Some(NOW_SECS + 300),
        "case=429-duration"
    );
}

#[tokio::test]
async fn final_attempt_live_error_heads_update_key_health() {
    let cases = [
        (429, KeyLifecycle::Cooldown, None),
        (503, KeyLifecycle::Cooldown, None),
        (
            401,
            KeyLifecycle::Disabled,
            Some(DisableReason::InvalidCredential),
        ),
        (
            403,
            KeyLifecycle::Disabled,
            Some(DisableReason::InvalidCredential),
        ),
        (422, KeyLifecycle::Active, None),
    ];
    for (code, lifecycle, reason) in cases {
        let scripts = vec![unreachable(), unreachable(), live(code)];
        let (service, _clock) = service(scripts, &["key-a", "key-b", "key-c"]).await;
        let mut exchange = open(&service).await.expect("live head passes through");
        assert_eq!(exchange.head().status(), code, "case=status-{code}");
        assert_eq!(
            exchange.next_chunk().await.expect("chunk"),
            Some(b"{}".to_vec()),
            "case=body-{code}"
        );
        let last = status(&service, "key-c");
        assert_eq!(last.lifecycle(), lifecycle, "case=lifecycle-{code}");
        assert_eq!(last.disabled_reason(), reason, "case=reason-{code}");
    }
}

#[tokio::test]
async fn final_attempt_storage_race_leaves_the_key_active() {
    // `key-x` is pooled but has no stored material: a local race, never an
    // upstream observation.
    let (service, _clock) = service(
        vec![unreachable(), unreachable()],
        &["key-a", "key-b", "key-x"],
    )
    .await;
    assert!(open(&service).await.is_err(), "case=terminal");
    assert_eq!(
        status(&service, "key-x").lifecycle(),
        KeyLifecycle::Active,
        "case=race-not-counted"
    );
}

#[tokio::test]
async fn key_removed_mid_flight_fails_over_to_a_healthy_key() {
    let (service, _clock) = service(vec![unreachable(), live(200)], &["key-a", "key-b"]).await;
    let pool = Arc::downgrade(&service);
    service.upstream().on_open(move |attempt| {
        if attempt == 1 {
            let service = pool.upgrade().expect("service alive");
            service
                .remove_pool_key(&KeyId::new("key-a"))
                .expect("key-a pooled");
        }
    });
    let exchange = open(&service).await.expect("healthy key serves");
    assert_eq!(exchange.head().status(), 200, "case=served");
    assert_eq!(
        service.upstream().attempt_secrets(),
        vec!["oc_sk_aaa", "oc_sk_bbb"],
        "case=fresh-key-selected"
    );
}

#[tokio::test]
async fn keys_removed_mid_flight_stay_within_the_attempt_cap() {
    let (service, _clock) = service(vec![], &["key-a", "key-b", "key-c"]).await;
    let pool = Arc::downgrade(&service);
    service.upstream().on_open(move |attempt| {
        let service = pool.upgrade().expect("service alive");
        let id = KeyId::new(["key-a", "key-b", "key-c"][(attempt - 1) % 3]);
        // Removing and re-adding keeps the pool full of fresh candidates.
        service.remove_pool_key(&id).expect("pooled");
        if attempt > 1 {
            service.add_pool_key(KeyId::new("key-a")).ok();
        }
    });
    assert!(open(&service).await.is_err(), "case=terminal");
    assert_eq!(service.upstream().attempt_count(), 3, "case=attempt-cap");
}
