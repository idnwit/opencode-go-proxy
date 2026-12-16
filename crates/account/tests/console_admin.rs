//! HTTP tests of the `/internal/console/admin/` mutation and pool endpoints.
//!
//! Covers the thin-console admin surface of `06-account-service.md`
//! member-and-admin rule 6: role enforcement, happy paths over the reused
//! console use cases, validation errors, and the last-known pool view fed
//! by sync reports.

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
const KEY_SECRET: &str = "oc_sk_secretmaterial000000";
const NEW_SECRET: &str = "oc_sk_brandnewkeymaterial01";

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

/// Builds an authorized request carrying the trusted member header.
fn member_call(method: &str, path: &str, member: &str, body: Option<Value>) -> Request<Body> {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("x-ocp-member", member)
        .header("content-type", "application/json");
    match body {
        Some(body) => request.body(Body::from(body.to_string())).unwrap(),
        None => request.body(Body::empty()).unwrap(),
    }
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

async fn seeded() -> (InMemoryStorage, axum::Router) {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-admin", Role::Admin).await;
    seed_member(&storage, "user-member", Role::Member).await;
    let router = test_router(storage.clone());
    (storage, router)
}

fn admin_call(method: &str, path: &str, body: Option<Value>) -> Request<Body> {
    member_call(method, path, "user-admin", body)
}

// --- role enforcement ---

#[tokio::test]
async fn admin_mutations_reject_member_role() {
    let (_storage, router) = seeded().await;
    let cases = [
        member_call(
            "PUT",
            "/internal/console/admin/members/user-member/policy",
            "user-member",
            Some(json!({"policy": null})),
        ),
        member_call(
            "DELETE",
            "/internal/console/admin/members/user-member/tokens/key-1",
            "user-member",
            None,
        ),
        member_call(
            "POST",
            "/internal/console/admin/teams",
            "user-member",
            Some(json!({"name": "team", "policy": {"dimensions": []}})),
        ),
        member_call(
            "POST",
            "/internal/console/admin/teams/team-1/members",
            "user-member",
            Some(json!({"user_id": "user-member"})),
        ),
        member_call(
            "DELETE",
            "/internal/console/admin/teams/team-1/members/user-member",
            "user-member",
            None,
        ),
        member_call("GET", "/internal/console/admin/pool", "user-member", None),
        member_call(
            "POST",
            "/internal/console/admin/pool/keys",
            "user-member",
            Some(json!({"key": NEW_SECRET})),
        ),
        member_call(
            "POST",
            "/internal/console/admin/pool/keys/uk-1/enabled",
            "user-member",
            Some(json!({"enabled": false})),
        ),
    ];
    for (index, request) in cases.into_iter().enumerate() {
        let (status, _) = call(&router, request).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "case=member-forbidden-{index}"
        );
    }
}

#[tokio::test]
async fn admin_mutations_reject_unknown_member_header() {
    let (_storage, router) = seeded().await;
    let request = member_call("GET", "/internal/console/admin/pool", "user-ghost", None);
    let (status, _) = call(&router, request).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "case=ghost-unauthenticated"
    );
}

// --- private policy ---

#[tokio::test]
async fn set_private_policy_updates_member_quota() {
    let (_storage, router) = seeded().await;
    let policy = json!({
        "policy": {
            "dimensions": [
                {"dimension": "tokens.total", "bound": {"kind": "finite", "limit": 500}},
                {"dimension": "cost.total", "bound": {"kind": "unlimited"}},
            ]
        }
    });
    let request = admin_call(
        "PUT",
        "/internal/console/admin/members/user-member/policy",
        Some(policy),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=set-policy");

    let request = admin_call("GET", "/internal/console/admin/members/user-member", None);
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=member-detail");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let dims = parsed["private_policy"]["dimensions"].as_array().unwrap();
    assert_eq!(dims.len(), 2, "case=policy-dims");

    // Clearing with null works too.
    let request = admin_call(
        "PUT",
        "/internal/console/admin/members/user-member/policy",
        Some(json!({"policy": null})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=clear-policy");
}

#[tokio::test]
async fn malformed_policy_rejects_closed() {
    let (_storage, router) = seeded().await;
    for (index, body) in [
        json!({"policy": {"dimensions": [{"dimension": "nope", "bound": {"kind": "finite", "limit": 1}}]}}),
        json!({"policy": {"dimensions": [{"dimension": "tokens.total", "bound": {"kind": "weird"}}]}}),
        json!({"policy": {"dimensions": "not-an-array"}}),
        // absent `policy` key must not silently clear the member's policy
        json!({}),
    ]
    .into_iter()
    .enumerate()
    {
        let request = admin_call(
            "PUT",
            "/internal/console/admin/members/user-member/policy",
            Some(body),
        );
        let (status, _) = call(&router, request).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "case=bad-policy-{index}");
    }
}

// --- admin token revocation ---

#[tokio::test]
async fn admin_revoke_member_token() {
    let (storage, router) = seeded().await;
    // Give the member a token through the self-service endpoint first.
    let request = member_call(
        "POST",
        "/internal/console/tokens",
        "user-member",
        Some(json!({"name": "laptop"})),
    );
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=create");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let id = parsed["id"].as_str().unwrap().to_owned();
    drop(storage);

    // Admin revokes it cross-member.
    let request = admin_call(
        "DELETE",
        &format!("/internal/console/admin/members/user-member/tokens/{id}"),
        None,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=admin-revoke");

    // Revoking a token id the member never owned is a 404, never a lie.
    let request = admin_call(
        "DELETE",
        "/internal/console/admin/members/user-member/tokens/key-ghost",
        None,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "case=ghost-token-404");
}

// --- teams ---

#[tokio::test]
async fn team_lifecycle_create_add_remove() {
    let (_storage, router) = seeded().await;
    let request = admin_call(
        "POST",
        "/internal/console/admin/teams",
        Some(json!({
            "name": "Platform",
            "policy": {"dimensions": [{"dimension": "tokens.total", "bound": {"kind": "finite", "limit": 1000}}]},
        })),
    );
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=create-team");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let team_id = parsed["team_id"].as_str().unwrap().to_owned();

    let request = admin_call(
        "POST",
        &format!("/internal/console/admin/teams/{team_id}/members"),
        Some(json!({"user_id": "user-member"})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=add-member");

    let request = admin_call(
        "GET",
        &format!("/internal/console/admin/teams/{team_id}"),
        None,
    );
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=team-detail");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        parsed["members"].as_array().unwrap().len(),
        1,
        "case=one-member"
    );

    let request = admin_call(
        "DELETE",
        &format!("/internal/console/admin/teams/{team_id}/members/user-member"),
        None,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=remove-member");
}

#[tokio::test]
async fn team_add_unknown_member_is_not_found() {
    let (_storage, router) = seeded().await;
    let request = admin_call(
        "POST",
        "/internal/console/admin/teams",
        Some(json!({"name": "Platform", "policy": {"dimensions": []}})),
    );
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=create-team");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let team_id = parsed["team_id"].as_str().unwrap().to_owned();

    let request = admin_call(
        "POST",
        &format!("/internal/console/admin/teams/{team_id}/members"),
        Some(json!({"user_id": "user-ghost"})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "case=ghost-member-404");
}

// --- pool ---

async fn seed_key(storage: &InMemoryStorage, id: &str) {
    let record = StoredUpstreamKey::new(
        ocp_kernel_keypool::KeyId::new(id),
        UpstreamKeySecret::new(KEY_SECRET.to_owned()),
        true,
        1,
    );
    storage.upsert_upstream_key(&record).await.unwrap();
}

async fn sync_once(router: &axum::Router, keys: Value) {
    let request = Request::builder()
        .method("POST")
        .uri("/internal/pool/sync")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"keys": keys}).to_string()))
        .unwrap();
    let (status, _) = call(router, request).await;
    assert_eq!(status, StatusCode::OK, "case=sync");
}

#[tokio::test]
async fn pool_view_renders_last_known_sync_state() {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-admin", Role::Admin).await;
    seed_key(&storage, "uk-1").await;
    let router = test_router(storage);

    sync_once(
        &router,
        json!([{
            "key_id": "uk-1",
            "sticky_sessions": 2,
            "meters": {
                "rolling": {"status": "rate_limited", "percent": 91, "resets_at_unix": NOW + 600, "observed_at_unix": NOW - 10}
            }
        }]),
    )
    .await;

    let request = admin_call("GET", "/internal/console/admin/pool", None);
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=pool-status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["last_known"], true, "case=last-known-flag");
    assert_eq!(parsed["total"], 1, "case=one-key");
    let row = &parsed["rows"][0];
    assert_eq!(row["key_id"], "uk-1", "case=row-id");
    assert_eq!(row["lifecycle"], "active", "case=row-state");
    assert_eq!(row["rate_limited_skip"], true, "case=rate-limited-skip");
    assert_eq!(row["sticky_sessions"], 2, "case=sticky");
    assert_eq!(row["rolling"]["percent"], 91, "case=rolling-meter");
    assert!(
        !body
            .iter()
            .map(|b| *b as char)
            .collect::<String>()
            .contains(KEY_SECRET),
        "case=no-key-material"
    );
}

#[tokio::test]
async fn pool_actions_write_storage_and_sync_propagates() {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-admin", Role::Admin).await;
    seed_key(&storage, "uk-1").await;
    let router = test_router(storage);

    // Add a key through the console endpoint: stored immediately, visible
    // in the pool view and in the next sync's authoritative set.
    let request = admin_call(
        "POST",
        "/internal/console/admin/pool/keys",
        Some(json!({"key": NEW_SECRET})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=add-key");

    let request = Request::builder()
        .method("POST")
        .uri("/internal/pool/sync")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"keys": []}).to_string()))
        .unwrap();
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=sync-status");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let keys = parsed["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2, "case=two-keys-authoritative");
    let added = keys
        .iter()
        .find(|key| key["material"] == NEW_SECRET)
        .expect("added key in authoritative set");
    let new_id = added["key_id"].as_str().unwrap().to_owned();
    assert_eq!(added["enabled"], true, "case=added-enabled");

    // Disable through the console endpoint; the next sync response carries
    // enabled=false with cause manual.
    let request = admin_call(
        "POST",
        &format!("/internal/console/admin/pool/keys/{new_id}/enabled"),
        Some(json!({"enabled": false})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=disable");

    let request = Request::builder()
        .method("POST")
        .uri("/internal/pool/sync")
        .header("authorization", format!("Bearer {TOKEN}"))
        .header("content-type", "application/json")
        .body(Body::from(json!({"keys": []}).to_string()))
        .unwrap();
    let (status, body) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=sync-after-disable");
    let parsed: Value = serde_json::from_slice(&body).unwrap();
    let disabled = parsed["keys"]
        .as_array()
        .unwrap()
        .iter()
        .find(|key| key["key_id"] == new_id)
        .expect("disabled key");
    assert_eq!(disabled["enabled"], false, "case=disabled-authoritative");
    assert_eq!(disabled["disable_cause"], "manual", "case=manual-cause");
}

#[tokio::test]
async fn pool_add_key_rejects_bad_shape_and_duplicates() {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-admin", Role::Admin).await;
    seed_key(&storage, "uk-1").await;
    let router = test_router(storage);

    let request = admin_call(
        "POST",
        "/internal/console/admin/pool/keys",
        Some(json!({"key": "not-a-key"})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "case=bad-shape");

    let request = admin_call(
        "POST",
        "/internal/console/admin/pool/keys",
        Some(json!({"key": KEY_SECRET})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::CONFLICT, "case=duplicate");

    // Enabling an unknown key is a 404, fail-closed.
    let request = admin_call(
        "POST",
        "/internal/console/admin/pool/keys/uk-ghost/enabled",
        Some(json!({"enabled": true})),
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "case=unknown-key");
}
