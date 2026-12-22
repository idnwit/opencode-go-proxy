//! Service-token authorization and in-process provisioning tests.
//!
//! Kept separate from `http.rs` so both integration test files stay below the
//! workspace file-size ceiling.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use ocp_account::{AccountCore, ServiceToken, provision_member, proxy_router, resolve_member};
use ocp_console_usecases::ConsoleError;
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_storage_contract::AccountStore;
use ocp_storage_inmem::InMemoryStorage;
use serde_json::json;
use tower::ServiceExt;

const NOW: u64 = 1_700_100_000;
const TOKEN: &str = "test-service-token-of-32-characters-or-more!";

fn core(storage: InMemoryStorage) -> Arc<AccountCore<InMemoryStorage>> {
    core_with_bootstrap(storage, Vec::new())
}

fn core_with_bootstrap(
    storage: InMemoryStorage,
    bootstrap: Vec<String>,
) -> Arc<AccountCore<InMemoryStorage>> {
    let clock: Arc<dyn Fn() -> u64 + Send + Sync> = Arc::new(|| NOW);
    let randomness: Arc<dyn Fn() -> [u8; 32] + Send + Sync> = Arc::new(|| [7u8; 32]);
    Arc::new(AccountCore::new(storage, randomness, clock).with_bootstrap_admins(bootstrap))
}

async fn call(router: &axum::Router, request: Request<Body>) -> (StatusCode, Bytes) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, body)
}

#[tokio::test]
async fn proxy_token_scheme_is_case_insensitive_and_required() {
    let router = proxy_router(
        ServiceToken::new(TOKEN).unwrap(),
        core(InMemoryStorage::new()),
    );
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    for (scheme, case) in [("bearer", "lowercase"), ("BEARER", "uppercase")] {
        let request = Request::builder()
            .method("POST")
            .uri("/proxy/auth/validate")
            .header("authorization", format!("{scheme} {TOKEN}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let (status, _) = call(&router, request).await;
        assert_eq!(status, StatusCode::OK, "case={case}");
    }
    let request = Request::builder()
        .method("POST")
        .uri("/proxy/auth/validate")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=missing");
}

#[tokio::test]
async fn short_service_tokens_are_rejected_by_type() {
    assert!(ServiceToken::new("too-short").is_err(), "case=short");
    assert!(ServiceToken::new(TOKEN).is_ok(), "case=valid");
}

#[tokio::test]
async fn provision_bootstrap_email_resolves_and_grants_admin_only() {
    let core = core_with_bootstrap(InMemoryStorage::new(), vec!["root@example.com".to_owned()]);

    // Bootstrap matching is case-insensitive server-side; the member enters
    // enabled because the verified email is bootstrap-listed.
    provision_member(
        &core,
        "bootstrap-user",
        "bootstrap-user",
        "ROOT@EXAMPLE.COM",
        "Root",
    )
    .await
    .unwrap();
    let bootstrap = resolve_member(&core, "bootstrap-user").await.unwrap();
    assert_eq!(bootstrap.role(), Role::Admin, "case=bootstrap-admin");

    // A non-bootstrap member starts disabled with the member role; the
    // Clerk organization-role claim is not consulted.
    provision_member(&core, "org-user", "org-user", "org@example.com", "Org")
        .await
        .unwrap();
    let member = core
        .storage
        .find_member(&UserId::new("org-user"))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(member.role(), Role::Member, "case=org-claim-ignored");
    assert!(!member.enabled(), "case=non-bootstrap-disabled");

    // Provisioning upgrades a stored member to admin when the verified email
    // later matches bootstrap config, and never demotes a stored admin.
    let upgraded = Member::new(
        UserId::new("org-user"),
        "org-user".to_owned(),
        "root@example.com".to_owned(),
        "Org".to_owned(),
        Role::Admin,
        true,
        None,
    )
    .unwrap();
    core.storage.upsert_member(&upgraded).await.unwrap();
    provision_member(&core, "org-user", "org-user", "root@example.com", "Org")
        .await
        .unwrap();
    assert_eq!(
        core.storage
            .find_member(&UserId::new("org-user"))
            .await
            .unwrap()
            .unwrap()
            .role(),
        Role::Admin,
        "case=stored-admin-kept"
    );
    provision_member(
        &core,
        "bootstrap-user",
        "bootstrap-user",
        "other@example.com",
        "Root",
    )
    .await
    .unwrap();
    assert_eq!(
        core.storage
            .find_member(&UserId::new("bootstrap-user"))
            .await
            .unwrap()
            .unwrap()
            .role(),
        Role::Admin,
        "case=admin-never-demoted"
    );
}

#[tokio::test]
async fn disabled_member_is_rejected_resolution() {
    let storage = InMemoryStorage::new();
    let disabled = Member::new(
        UserId::new("disabled-user"),
        "clerk-disabled".to_owned(),
        "disabled@example.com".to_owned(),
        "Disabled".to_owned(),
        Role::Member,
        false,
        None,
    )
    .unwrap();
    storage.upsert_member(&disabled).await.unwrap();
    let core = core(storage);
    assert!(
        matches!(
            resolve_member(&core, "disabled-user").await,
            Err(ConsoleError::Unauthenticated)
        ),
        "case=disabled-rejected"
    );
}

#[tokio::test]
async fn provisioning_upgrade_changes_only_the_stored_role() {
    for enabled in [true, false] {
        let storage = InMemoryStorage::new();
        let id = UserId::new("late-admin");
        let stored = Member::new(
            id.clone(),
            "clerk-late".to_owned(),
            "root@example.com".to_owned(),
            "Stored Name".to_owned(),
            Role::Member,
            enabled,
            None,
        )
        .unwrap()
        .with_trace_enabled(true);
        storage.upsert_member(&stored).await.unwrap();
        let core = core_with_bootstrap(storage, vec!["root@example.com".to_owned()]);
        provision_member(
            &core,
            "late-admin",
            "clerk-late",
            "root@example.com",
            "Claim Name",
        )
        .await
        .unwrap();
        let member = core.storage.find_member(&id).await.unwrap().unwrap();
        assert_eq!(member.role(), Role::Admin, "case=upgraded");
        assert_eq!(member.enabled(), enabled, "case=enablement-untouched");
        assert_eq!(member.display_name(), "Stored Name", "case=profile");
        assert!(member.trace_enabled(), "case=trace-untouched");
    }
}
