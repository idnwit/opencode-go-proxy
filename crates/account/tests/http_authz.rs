//! Split authorization and input-validation tests of the account-service HTTP router.
//!
//! Kept separate from `http.rs` so both integration test files stay below the
//! workspace file-size ceiling.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use ocp_account::{AccountCore, AccountServiceConfig, ServiceToken, account_router};
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_storage_contract::AccountStore;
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

#[tokio::test]
async fn distinct_pair_tokens_never_cross_authenticate() {
    let proxy_token = "proxy-service-token-of-32-characters-or-more!";
    let console_token = "console-service-token-of-32-characters-more!";
    let config = AccountServiceConfig::new_pair(
        ServiceToken::new(proxy_token).unwrap(),
        ServiceToken::new(console_token).unwrap(),
        vec![ADMIN_KEY.to_owned()],
    );
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| NOW);
    let randomness: Arc<dyn Fn() -> [u8; 32] + Send + Sync> = Arc::new(|| [7u8; 32]);
    let core = Arc::new(AccountCore::new(InMemoryStorage::new(), randomness, clock));
    let ops = ocp_account::erase_account!(core);
    let router = account_router(&config, ops);

    let validate_body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    let request = authed(
        post("/internal/auth/validate", validate_body.clone()),
        proxy_token,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::OK, "case=proxy-token-proxy-endpoint");
    let request = authed(
        post("/internal/auth/validate", validate_body),
        console_token,
    );
    let (status, _) = call(&router, request).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "case=console-token-rejected-on-proxy-endpoint"
    );

    let provision = json!({
        "subject": "user-1",
        "email": "user@example.com",
        "display_name": "User One"
    });
    let mut request = authed(
        post("/internal/console/provision", provision.clone()),
        console_token,
    );
    request
        .headers_mut()
        .insert("x-ocp-member", "user-1".parse().unwrap());
    let (status, _) = call(&router, request).await;
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "case=console-token-console-endpoint"
    );
    let mut request = authed(post("/internal/console/provision", provision), proxy_token);
    request
        .headers_mut()
        .insert("x-ocp-member", "user-1".parse().unwrap());
    let (status, _) = call(&router, request).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "case=proxy-token-rejected-on-console-endpoint"
    );
}

#[tokio::test]
async fn provision_org_role_and_bootstrap_email_resolve_and_refresh_roles() {
    let storage = InMemoryStorage::new();
    let config = AccountServiceConfig::new(
        ServiceToken::new(TOKEN).unwrap(),
        vec![ADMIN_KEY.to_owned()],
    )
    .with_bootstrap_admins(vec!["root@example.com".to_owned()]);
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| NOW);
    let randomness: Arc<dyn Fn() -> [u8; 32] + Send + Sync> = Arc::new(|| [7u8; 32]);
    let core = Arc::new(
        AccountCore::new(storage, randomness, clock)
            .with_bootstrap_admins(vec!["root@example.com".to_owned()]),
    );
    let ops = ocp_account::erase_account!(core);
    let router = account_router(&config, ops);

    let provision = |user: &str, email: &str, org_role: Option<&str>| {
        let mut request = authed(
            post(
                "/internal/console/provision",
                json!({
                    "subject": user,
                    "email": email,
                    "display_name": "User",
                    "org_role": org_role,
                }),
            ),
            TOKEN,
        );
        request
            .headers_mut()
            .insert("x-ocp-member", user.parse().unwrap());
        request
    };
    let admin_members = |user: &str| {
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

    // Bootstrap matching is case-insensitive server-side, aligned with local
    // Clerk role resolution.
    let (status, _) = call(
        &router,
        provision("bootstrap-user", "ROOT@EXAMPLE.COM", None),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=bootstrap-provision");
    let (status, _) = call(&router, admin_members("bootstrap-user")).await;
    assert_eq!(status, StatusCode::OK, "case=bootstrap-admin");

    // Verified org-role evidence provisions admin without any client-chosen
    // local role field.
    let (status, _) = call(
        &router,
        provision("org-user", "org@example.com", Some("admin")),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=org-provision");
    let (status, _) = call(&router, admin_members("org-user")).await;
    assert_eq!(status, StatusCode::OK, "case=org-admin");

    // The same provisioning path refreshes stored role when verified inputs
    // change: removing org-admin evidence demotes without a restart, and
    // restoring it promotes again.
    let (status, _) = call(&router, provision("org-user", "org@example.com", None)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=demote-provision");
    let (status, _) = call(&router, admin_members("org-user")).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "case=role-refresh-demoted");
    let (status, _) = call(
        &router,
        provision("org-user", "org@example.com", Some("admin")),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT, "case=promote-provision");
    let (status, _) = call(&router, admin_members("org-user")).await;
    assert_eq!(status, StatusCode::OK, "case=role-refresh-promoted");
}

#[tokio::test]
async fn console_requests_reject_invalid_status_and_out_of_range_limit() {
    let storage = InMemoryStorage::new();
    seed_member(&storage, "user-1", Role::Member).await;
    let router = test_router(storage);
    let get = |uri: String| {
        let mut request = authed(
            Request::builder()
                .method("GET")
                .uri(uri)
                .body(Body::empty())
                .unwrap(),
            TOKEN,
        );
        request
            .headers_mut()
            .insert("x-ocp-member", "user-1".parse().unwrap());
        request
    };
    for (uri, case) in [
        ("/internal/console/requests?status=bogus", "invalid-status"),
        ("/internal/console/requests?limit=0", "zero-limit"),
        ("/internal/console/requests?limit=201", "over-cap-limit"),
    ] {
        let (status, _) = call(&router, get(uri.to_owned())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "case={case}");
    }
    let (status, _) = call(
        &router,
        get("/internal/console/requests?status=completed&limit=200".to_owned()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "case=valid-bounds");
}
