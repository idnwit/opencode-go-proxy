//! HTTP tests of the console-service `/proxy/` router over in-memory storage.
//!
//! Exercises the real axum stack through `tower::ServiceExt::oneshot`:
//! service-token authentication, validate, usage report, pool sync, and the
//! absence of the removed internal console and machine-admin surfaces.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use ocp_account::{AccountCore, ServiceToken, proxy_router};
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_storage_contract::{
    AccountStore, AliasAuditEntry, AliasChange, AliasStore, AliasTarget, KeyPoolStore, StoredAlias,
    StoredUpstreamKey, UpstreamKeySecret,
};
use ocp_storage_inmem::InMemoryStorage;
use serde_json::{Value, json};
use tower::ServiceExt;

const NOW: u64 = 1_700_100_000;
const TOKEN: &str = "test-service-token-of-32-characters-or-more!";

fn test_router(storage: InMemoryStorage) -> axum::Router {
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| NOW);
    let randomness: Arc<dyn Fn() -> [u8; 32] + Send + Sync> = Arc::new(|| [7u8; 32]);
    let core = Arc::new(AccountCore::new(storage, randomness, clock));
    proxy_router(ServiceToken::new(TOKEN).unwrap(), core)
}

async fn call(router: &axum::Router, request: Request<Body>) -> (StatusCode, Bytes) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, body)
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn post(path: &str, body: Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn authed(mut request: Request<Body>, token: &str) -> Request<Body> {
    request
        .headers_mut()
        .insert("authorization", format!("Bearer {token}").parse().unwrap());
    request
}

async fn seed_member(storage: &InMemoryStorage, id: &str, role: Role) {
    let member = Member::new(
        UserId::new(id),
        format!("clerk-{id}"),
        format!("{id}@example.com"),
        format!("Member {id}"),
        role,
        true,
        None,
    )
    .unwrap();
    storage.upsert_member(&member).await.unwrap();
}

// --- service-token authentication ---

#[tokio::test]
async fn proxy_endpoints_reject_missing_service_token() {
    let router = test_router(InMemoryStorage::new());
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    let (status, _) = call(&router, post("/proxy/auth/validate", body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=no-token");
}

#[tokio::test]
async fn proxy_endpoints_reject_wrong_service_token() {
    let router = test_router(InMemoryStorage::new());
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    let request = authed(
        post("/proxy/auth/validate", body),
        "wrong-but-long-enough-service-token-value",
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=wrong-token");
}

#[tokio::test]
async fn removed_internal_console_and_admin_surfaces_are_absent() {
    let router = test_router(InMemoryStorage::new());
    let cases = [
        ("GET", "/internal/console/dashboard"),
        ("GET", "/admin/pool"),
        ("GET", "/admin/pool/keys"),
        ("POST", "/internal/auth/validate"),
        ("POST", "/internal/usage/report"),
        ("POST", "/internal/pool/sync"),
    ];
    for (method, path) in cases {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header("authorization", format!("Bearer {TOKEN}"))
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap();
        let (status, _) = call(&router, request).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "case={method} {path}");
    }
}

// --- validate ---

#[tokio::test]
async fn validate_unknown_key_roundtrip() {
    let router = test_router(InMemoryStorage::new());
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    let request = authed(post("/proxy/auth/validate", body), TOKEN);
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["outcome"], "unknown_key", "case=outcome");
}

// --- report + ring buffer ---

#[tokio::test]
async fn report_populates_ring_buffer_and_deduplicates() {
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| NOW);
    let randomness: Arc<dyn Fn() -> [u8; 32] + Send + Sync> = Arc::new(|| [7u8; 32]);
    let core = Arc::new(AccountCore::new(InMemoryStorage::new(), randomness, clock));
    let router = proxy_router(ServiceToken::new(TOKEN).unwrap(), Arc::clone(&core));

    let record = json!({
        "record": {
            "id": "ur-live-1",
            "timestamp_unix_ms": NOW * 1_000,
            "user_id": "user-1",
            "downstream_key_id": "key-1",
            "upstream_key_id": "uk-1",
            "session_id": "sess",
            "provider": "zen",
            "protocol": "messages",
            "status": "completed",
            "total_ms": 10,
            "model": "model-a",
            "input_tokens": 60,
            "output_tokens": 0,
            "request_body": "{\"model\":\"model-a\"}",
            "response_body": "{\"id\":\"resp-live-1\"}",
        }
    });
    let request = authed(post("/proxy/usage/report", record.clone()), TOKEN);
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=report-ok");

    // Duplicate delivery is a success no-op.
    let dup_request = authed(post("/proxy/usage/report", record), TOKEN);
    let (status, _) = call(&router, dup_request).await;
    assert_eq!(status, StatusCode::OK, "case=duplicate-ok");

    let recent = core.ring_buffer().recent_all();
    assert_eq!(recent.len(), 1, "case=deduped-in-ring-buffer");
    assert_eq!(recent[0].id, "ur-live-1", "case=id");
    assert_eq!(recent[0].provider, "zen", "case=provider");
    assert_eq!(
        recent[0].request_body.as_deref(),
        Some("{\"model\":\"model-a\"}"),
        "case=request-body"
    );
    assert_eq!(
        recent[0].response_body.as_deref(),
        Some("{\"id\":\"resp-live-1\"}"),
        "case=response-body"
    );
}

// --- rollup + validate integration ---

#[tokio::test]
async fn rollup_then_validate_enforces_month_usage() {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-1", Role::Member).await;
    // Private policy: 100 tokens total.
    let mut dimensions = std::collections::BTreeMap::new();
    dimensions.insert(
        ocp_kernel_quota::Dimension::TokensTotal,
        ocp_kernel_quota::QuotaBound::Finite(100),
    );
    use ocp_storage_contract::QuotaStore;
    storage
        .set_private_policy(
            &UserId::new("user-1"),
            Some(ocp_kernel_quota::QuotaPolicy::from_dimensions(dimensions)),
        )
        .await
        .unwrap();
    // Token for the member.
    use ocp_kernel_accounts::{
        DownstreamKeyId, DownstreamToken, PlaintextToken, TokenName, TokenStatus, hash_token,
    };
    let plaintext = PlaintextToken::new("ocp_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa1").unwrap();
    let hash = hash_token(&plaintext);
    let token = DownstreamToken::new(
        DownstreamKeyId::new("key-1"),
        UserId::new("user-1"),
        TokenName::new("default").unwrap(),
        hash,
        TokenStatus::Active,
        NOW - 100,
        None,
    );
    storage.create_token(&token).await.unwrap();

    let router = test_router(storage);

    // Rollup 60 tokens of usage; then another 60 — the second crosses the limit.
    // NOW = 1_700_100_000 -> 2023-11-16 UTC.
    for index in [1u8, 2] {
        let rollup_req = json!({
            "batch_id": format!("batch-{index}"),
            "entries": [{
                "utc_day": "2023-11-16",
                "user_id": "user-1",
                "downstream_key_id": "key-1",
                "model": "model-a",
                "protocol": "messages",
                "provider": "zen",
                "requests": 1,
                "completed_or_incomplete": 1,
                "input_tokens": 60,
                "output_tokens": 0,
                "reasoning_tokens": 0,
                "cache_read_tokens": 0,
                "cache_write_tokens": 0,
                "cost_micro_usd": 0,
                "allowance": 0
            }]
        });
        let request = authed(post("/proxy/usage/rollup", rollup_req), TOKEN);
        let (status, _) = call(&router, request).await;
        assert_eq!(status, StatusCode::OK, "case=rollup-{index}");
    }
    // Duplicate delivery of batch-2 is a success no-op.
    let duplicate = json!({
        "batch_id": "batch-2",
        "entries": [{
            "utc_day": "2023-11-16",
            "user_id": "user-1",
            "downstream_key_id": "key-1",
            "model": "model-a",
            "protocol": "messages",
            "provider": "zen",
            "requests": 1,
            "completed_or_incomplete": 1,
            "input_tokens": 60,
            "output_tokens": 0,
            "reasoning_tokens": 0,
            "cache_read_tokens": 0,
            "cache_write_tokens": 0,
            "cost_micro_usd": 0,
            "allowance": 0
        }]
    });
    let request = authed(post("/proxy/usage/rollup", duplicate), TOKEN);
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=duplicate-rollup-accepted");

    // Validate now: usage is 120 (not 180 — the duplicate deduped), limit 100.
    let hash_hex = hex_of(hash.as_bytes());
    let body = json!({"key_hash": hash_hex, "model": "muse-large"});
    let request = authed(post("/proxy/auth/validate", body), TOKEN);
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=validate-status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["outcome"], "known", "case=known");
    assert_eq!(
        parsed["quota"]["verdict"], "deny",
        "case=deny-at-120-of-100"
    );
    assert_eq!(
        parsed["quota"]["dimension"], "tokens.total",
        "case=dimension"
    );
}

// --- pool sync ---

#[tokio::test]
async fn pool_sync_returns_authoritative_keys_and_latches() {
    let storage = InMemoryStorage::new();
    let record = StoredUpstreamKey::new(
        ocp_kernel_keypool::KeyId::new("uk-1"),
        UpstreamKeySecret::new("oc_sk_secretmaterial000000".to_owned()),
        true,
        1,
    );
    storage.upsert_upstream_key(&record).await.unwrap();
    let alias = StoredAlias::new(
        "fast",
        vec![AliasTarget::new("opencode-go", "kimi-k3", 70).unwrap()],
        1,
        2,
    )
    .unwrap();
    let audit = AliasAuditEntry::new(
        "seed-audit",
        "fast",
        "seed",
        vec![],
        alias.targets().to_vec(),
        2,
    )
    .unwrap();
    storage
        .apply_alias_change(AliasChange::Create(alias), audit)
        .await
        .unwrap();
    let router = test_router(storage);

    let report = json!({
        "keys": [{
            "key_id": "uk-1",
            "sticky_sessions": 2,
            "meters": {},
            "last_failure": "invalid_credential",
            "invalid_credential_observed_at_unix": 100,
        }]
    });
    let request = authed(post("/proxy/pool/sync", report), TOKEN);
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=sync-status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["keys"][0]["key_id"], "uk-1", "case=key-id");
    assert_eq!(parsed["keys"][0]["enabled"], false, "case=latched");
    assert_eq!(
        parsed["keys"][0]["disable_cause"], "invalid_credential",
        "case=cause"
    );
    assert_eq!(
        parsed["keys"][0]["material"], "oc_sk_secretmaterial000000",
        "case=material-crosses-channel"
    );
    assert_eq!(parsed["aliases"][0]["id"], "fast", "case=alias-id");
    assert_eq!(
        parsed["aliases"][0]["targets"][0]["model"], "kimi-k3",
        "case=alias-target"
    );
}
