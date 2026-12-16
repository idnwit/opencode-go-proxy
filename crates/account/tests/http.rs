//! End-to-end HTTP tests of the account-service router over in-memory storage.
//!
//! Exercises the real axum stack through `tower::ServiceExt::oneshot`:
//! service-token authentication, the internal endpoints, the machine admin
//! surface, and the console endpoints with trusted-header identity.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use ocp_account::{AccountCore, AccountServiceConfig, ServiceToken, account_router};
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_storage_contract::{AccountStore, KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;
use serde_json::{Value, json};
use tower::ServiceExt;

const NOW: u64 = 1_700_100_000;
const TOKEN: &str = "test-service-token-of-32-characters-or-more!";
const ADMIN_KEY: &str = "test-machine-admin-key";

fn test_router(storage: InMemoryStorage) -> axum::Router {
    let config = AccountServiceConfig::new(
        ServiceToken::new(TOKEN).unwrap(),
        vec![ADMIN_KEY.to_owned()],
    );
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| NOW);
    let randomness: Arc<dyn Fn() -> [u8; 32] + Send + Sync> = Arc::new(|| [7u8; 32]);
    let core = Arc::new(AccountCore::new(storage, randomness, clock));
    let ops = ocp_account::erase_account!(core);
    account_router(&config, ops)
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
async fn internal_endpoints_reject_missing_service_token() {
    let router = test_router(InMemoryStorage::new());
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    let (status, _) = call(&router, post("/internal/auth/validate", body)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=no-token");
}

#[tokio::test]
async fn internal_endpoints_reject_wrong_service_token() {
    let router = test_router(InMemoryStorage::new());
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    let request = authed(
        post("/internal/auth/validate", body),
        "wrong-but-long-enough-service-token-value",
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=wrong-token");
}

#[tokio::test]
async fn service_token_never_authenticates_machine_admin() {
    let router = test_router(InMemoryStorage::new());
    let request = authed(
        Request::builder()
            .method("GET")
            .uri("/admin/pool/keys")
            .body(Body::empty())
            .unwrap(),
        TOKEN,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=service-not-machine");
}

// --- validate ---

#[tokio::test]
async fn validate_unknown_key_roundtrip() {
    let router = test_router(InMemoryStorage::new());
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    let request = authed(post("/internal/auth/validate", body), TOKEN);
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
        let request = authed(post("/internal/usage/report", record), TOKEN);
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
    let request = authed(post("/internal/usage/report", duplicate), TOKEN);
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=duplicate-accepted");

    // Validate now: usage is 120 (not 180 — the duplicate deduped), limit 100.
    let hash_hex = hex_of(hash.as_bytes());
    let body = json!({"key_hash": hash_hex, "model": "muse-large"});
    let request = authed(post("/internal/auth/validate", body), TOKEN);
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
    let request = authed(post("/internal/pool/sync", report), TOKEN);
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

#[tokio::test]
async fn machine_pool_status_reads_last_known_sync_state_and_meters() {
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
            "sticky_sessions": 3,
            "cooldown_until_unix": NOW + 300,
            "meters": {
                "rolling": {
                    "status": "rate_limited",
                    "percent": 91,
                    "resets_at_unix": NOW + 600,
                    "observed_at_unix": NOW - 10
                },
                "monthly": {
                    "status": "ok",
                    "percent": 42,
                    "resets_at_unix": NOW + 86_400,
                    "observed_at_unix": NOW - 10
                }
            }
        }]
    });
    let request = authed(post("/internal/pool/sync", report), TOKEN);
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=sync-status");

    let request = authed(
        Request::builder()
            .method("GET")
            .uri("/admin/pool")
            .body(Body::empty())
            .unwrap(),
        ADMIN_KEY,
    );
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=pool-status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let key = &parsed["keys"][0];
    assert_eq!(key["id"], "uk-1", "case=key-present");
    assert_eq!(key["state"], "cooldown", "case=runtime-state");
    assert_eq!(key["sticky_sessions"], 3, "case=sticky-count");
    assert_eq!(
        key["meters"]["rolling"]["percent"], 91,
        "case=rolling-meter"
    );
    assert_eq!(
        key["meters"]["monthly"]["status"], "ok",
        "case=monthly-meter"
    );
}

// --- machine admin ---

#[tokio::test]
async fn machine_admin_roundtrip_with_machine_key() {
    let router = test_router(InMemoryStorage::new());
    let request = authed(
        Request::builder()
            .method("GET")
            .uri("/admin/pool/keys")
            .body(Body::empty())
            .unwrap(),
        ADMIN_KEY,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=machine-admin-ok");
}

// --- console endpoints ---

#[tokio::test]
async fn console_dashboard_requires_member_header() {
    let router = test_router(InMemoryStorage::new());
    let request = authed(
        Request::builder()
            .method("GET")
            .uri("/internal/console/dashboard")
            .body(Body::empty())
            .unwrap(),
        TOKEN,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=no-member-header");
}

#[tokio::test]
async fn console_token_flow_end_to_end() {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-1", Role::Member).await;
    let router = test_router(storage);

    // Create a token through the console endpoint.
    let mut request = authed(
        post("/internal/console/tokens", json!({"name": "laptop"})),
        TOKEN,
    );
    request
        .headers_mut()
        .insert("x-ocp-member", "user-1".parse().unwrap());
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=create-status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["name"], "laptop", "case=create-name");
    let plaintext = parsed["plaintext"].as_str().unwrap().to_owned();
    assert!(plaintext.starts_with("ocp_"), "case=plaintext-reveal");
    let id = parsed["id"].as_str().unwrap().to_owned();

    // List shows the token without plaintext.
    let mut request = authed(
        Request::builder()
            .method("GET")
            .uri("/internal/console/tokens")
            .body(Body::empty())
            .unwrap(),
        TOKEN,
    );
    request
        .headers_mut()
        .insert("x-ocp-member", "user-1".parse().unwrap());
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=list-status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        parsed["tokens"].as_array().unwrap().len(),
        1,
        "case=one-token"
    );
    assert!(
        !body
            .iter()
            .map(|b| *b as char)
            .collect::<String>()
            .contains(&plaintext),
        "case=no-plaintext-in-list"
    );

    // Revoke it.
    let mut request = authed(
        Request::builder()
            .method("DELETE")
            .uri(format!("/internal/console/tokens/{id}"))
            .body(Body::empty())
            .unwrap(),
        TOKEN,
    );
    request
        .headers_mut()
        .insert("x-ocp-member", "user-1".parse().unwrap());
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=revoke-status");
}

#[tokio::test]
async fn console_admin_endpoints_enforce_role() {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-member", Role::Member).await;
    seed_member(&storage, "user-admin", Role::Admin).await;
    let router = test_router(storage);

    let for_user = |user: &str| {
        let mut request = authed(
            Request::builder()
                .method("GET")
                .uri("/internal/console/admin/members")
                .body(Body::empty())
                .unwrap(),
            TOKEN,
        );
        request
            .headers_mut()
            .insert("x-ocp-member", user.parse().unwrap());
        request
    };
    let (status, _) = call(&router, for_user("user-member")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "case=member-forbidden");
    let (status, body) = call(&router, for_user("user-admin")).await;
    assert_eq!(status, StatusCode::OK, "case=admin-ok");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        parsed["members"].as_array().unwrap().len(),
        2,
        "case=two-members"
    );
}
