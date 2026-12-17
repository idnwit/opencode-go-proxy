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
use ocp_storage_contract::{AccountStore, KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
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

// --- report + validate integration ---

#[tokio::test]
async fn report_then_validate_enforces_month_usage() {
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
    let month_start_ms = ocp_kernel_quota::QuotaPeriod::containing(NOW).starts_at_unix() * 1_000;

    // Report 60 tokens of usage; then another 60 — the second crosses the limit.
    for (index, tokens) in [(1u8, 60u64), (2, 60)] {
        let record = json!({
            "record": {
                "id": format!("ur-{index}"),
                "timestamp_unix_ms": month_start_ms + 60_000,
                "user_id": "user-1",
                "downstream_key_id": "key-1",
                "upstream_key_id": "uk-1",
                "session_id": "sess",
                "protocol": "messages",
                "status": "completed",
                "total_ms": 10,
                "model": "model-a",
                "input_tokens": tokens,
                "output_tokens": 0,
            }
        });
        let request = authed(post("/proxy/usage/report", record), TOKEN);
        let (status, _) = call(&router, request).await;
        assert_eq!(status, StatusCode::OK, "case=report-{index}");
    }
    // Duplicate delivery of ur-2 is a success no-op.
    let duplicate = json!({
        "record": {
            "id": "ur-2",
            "timestamp_unix_ms": month_start_ms + 60_000,
            "user_id": "user-1",
            "downstream_key_id": "key-1",
            "upstream_key_id": "uk-1",
            "session_id": "sess",
            "protocol": "messages",
            "status": "completed",
            "total_ms": 10,
            "model": "model-a",
            "input_tokens": 60,
            "output_tokens": 0,
        }
    });
    let request = authed(post("/proxy/usage/report", duplicate), TOKEN);
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=duplicate-accepted");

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
}
