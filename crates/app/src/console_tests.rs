//! In-process console adapter tests: stored-role resolution, disabled
//! rejection, and directory fallback over the real account core.

use std::sync::Arc;

use ocp_account::{AccountCore, AccountOperations};
use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, SessionToken,
    SessionVerdict, SessionVerifier,
};
use ocp_console_web::{ConsoleOperations, WebConfig};
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_kernel_keypool::{DisableReason, KeyId, KeyLifecycle};
use ocp_storage_contract::{AccountStore, KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;

use crate::compose_console::console_web;

const NOW: u64 = 1_700_100_000;

struct StubIdentity {
    user: String,
    email: Option<String>,
    claim_role: Role,
    org_role: Option<String>,
}

impl StubIdentity {
    fn identity(&self) -> ConsoleIdentity {
        ConsoleIdentity::new(
            UserId::new(self.user.clone()),
            self.claim_role,
            "stub-session".to_owned(),
        )
        .with_email(self.email.clone())
        .with_org_role(self.org_role.clone())
    }
}

impl SessionVerifier for StubIdentity {
    async fn verify(&self, _token: &SessionToken) -> Result<SessionVerdict, ConsoleError> {
        Ok(SessionVerdict::Valid(self.identity()))
    }
}

impl IdentityDirectory for StubIdentity {
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError> {
        Ok(IdentityProfile::new(
            subject.to_owned(),
            self.email
                .clone()
                .unwrap_or_else(|| "fallback@example.com".to_owned()),
            "Stub User".to_owned(),
        ))
    }
    async fn revoke_session(&self, _session_id: &str) -> Result<(), ConsoleError> {
        Ok(())
    }
}

fn web_config() -> WebConfig {
    WebConfig::new("127.0.0.1:0".to_owned(), "http://localhost".to_owned()).expect("web config")
}

fn console(
    storage: &InMemoryStorage,
    bootstrap: &[&str],
    identity: StubIdentity,
) -> impl ConsoleOperations + use<> {
    let bootstrap: Vec<String> = bootstrap.iter().map(|email| (*email).to_owned()).collect();
    let core = AccountCore::new(storage.clone(), Arc::new(|| NOW));
    console_web(&core, identity, &bootstrap, web_config())
}

/// The account core and the console over it, wired like `build_console`.
fn wired(
    storage: &InMemoryStorage,
) -> (AccountCore<InMemoryStorage>, impl ConsoleOperations + use<>) {
    let core = AccountCore::new(storage.clone(), Arc::new(|| NOW));
    let identity = StubIdentity {
        user: "root".to_owned(),
        email: None,
        claim_role: Role::Admin,
        org_role: None,
    };
    let console = console_web(&core, identity, &[], web_config());
    (core, console)
}

fn admin() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("root"), Role::Admin, "stub-session".to_owned())
}

#[tokio::test]
async fn provision_resolves_stored_role_instead_of_claim_role() {
    let storage = InMemoryStorage::new();

    // The claim says member, but bootstrap email resolution stores admin.
    let promoted = StubIdentity {
        user: "u1".to_owned(),
        email: Some("root@example.com".to_owned()),
        claim_role: Role::Member,
        org_role: None,
    };
    let promoted_request = promoted.identity();
    let promoted_claim = console(&storage, &["root@example.com"], promoted);
    let identity = promoted_claim
        .provision(promoted_request)
        .await
        .expect("provision succeeds");
    assert_eq!(
        identity.role(),
        Role::Admin,
        "case=bootstrap overrides member claim"
    );
    let stored = storage
        .find_member(&UserId::new("u1"))
        .await
        .expect("member lookup")
        .expect("member");
    assert_eq!(stored.role(), Role::Admin, "case=stored bootstrap admin");

    // The claim says admin, but neither bootstrap email nor any other input
    // grants it; the member starts disabled so resolution rejects until an
    // admin activates the account.
    let demoted = StubIdentity {
        user: "u2".to_owned(),
        email: Some("other@example.com".to_owned()),
        claim_role: Role::Admin,
        org_role: None,
    };
    let demoted_request = demoted.identity();
    let demoted_claim = console(&storage, &["root@example.com"], demoted);
    let result = demoted_claim.provision(demoted_request).await;
    assert!(
        matches!(result, Err(ConsoleError::Unauthenticated)),
        "case=non-bootstrap member starts disabled"
    );
    let stored = storage
        .find_member(&UserId::new("u2"))
        .await
        .expect("member lookup")
        .expect("member");
    assert_eq!(stored.role(), Role::Member, "case=stored member role");
    assert!(!stored.enabled(), "case=stored member disabled");

    // The Clerk organization-role claim grants nothing: org admins are
    // ordinary members until an admin activates and promotes them.
    let org = StubIdentity {
        user: "u3".to_owned(),
        email: Some("org@example.com".to_owned()),
        claim_role: Role::Member,
        org_role: Some("admin".to_owned()),
    };
    let org_request = org.identity();
    let org_admin = console(&storage, &["root@example.com"], org);
    let result = org_admin.provision(org_request).await;
    assert!(
        matches!(result, Err(ConsoleError::Unauthenticated)),
        "case=org claim ignored"
    );
    let stored = storage
        .find_member(&UserId::new("u3"))
        .await
        .expect("member lookup")
        .expect("member");
    assert_eq!(stored.role(), Role::Member, "case=org role not admin");
}

#[tokio::test]
async fn provision_rejects_disabled_stored_member() {
    let storage = InMemoryStorage::new();
    let disabled = Member::new(
        UserId::new("u1"),
        "subject-u1".to_owned(),
        "root@example.com".to_owned(),
        "Root".to_owned(),
        Role::Admin,
        false,
        None,
    )
    .expect("valid disabled member");
    storage
        .upsert_member(&disabled)
        .await
        .expect("seed disabled member");
    let verifier = StubIdentity {
        user: "u1".to_owned(),
        email: Some("root@example.com".to_owned()),
        claim_role: Role::Member,
        org_role: None,
    };
    let request = verifier.identity();
    let console = console(&storage, &["root@example.com"], verifier);
    let result = console.provision(request).await;
    assert!(
        matches!(result, Err(ConsoleError::Unauthenticated)),
        "case=disabled stored member rejected"
    );
    let stored = storage
        .find_member(&UserId::new("u1"))
        .await
        .expect("member lookup")
        .expect("member");
    assert!(!stored.enabled(), "case=enablement not mutated");
}

#[tokio::test]
async fn provision_falls_back_to_directory_when_claims_have_no_email() {
    let storage = InMemoryStorage::new();
    let verifier = StubIdentity {
        user: "u4".to_owned(),
        email: None,
        claim_role: Role::Member,
        org_role: None,
    };
    let request = verifier.identity();
    let console = console(&storage, &["root@example.com"], verifier);
    let result = console.provision(request).await;
    // The directory fallback provisions the member, but a non-bootstrap
    // email starts disabled so resolution rejects the session.
    assert!(
        matches!(result, Err(ConsoleError::Unauthenticated)),
        "case=provisioned member disabled"
    );
    let stored = storage
        .find_member(&UserId::new("u4"))
        .await
        .expect("member lookup")
        .expect("member");
    assert_eq!(
        stored.email(),
        "fallback@example.com",
        "case=directory profile used"
    );
    assert!(!stored.enabled(), "case=non-bootstrap disabled");
}

#[tokio::test]
async fn directory_email_grants_bootstrap_admin_when_claims_have_no_email() {
    let storage = InMemoryStorage::new();
    let verifier = StubIdentity {
        user: "u5".to_owned(),
        email: None,
        claim_role: Role::Member,
        org_role: None,
    };
    let request = verifier.identity();
    let identity = console(&storage, &["FALLBACK@example.com"], verifier)
        .provision(request)
        .await
        .expect("bootstrap member enters enabled");
    assert_eq!(identity.role(), Role::Admin, "case=directory bootstrap");
    assert_eq!(identity.session_id(), "stub-session", "case=session kept");
    assert_eq!(identity.email(), None, "case=claims stay claims");
}

#[tokio::test]
async fn verified_email_claim_provisions_without_the_directory() {
    let storage = InMemoryStorage::new();
    let verifier = StubIdentity {
        user: "u6".to_owned(),
        email: Some("root@example.com".to_owned()),
        claim_role: Role::Member,
        org_role: None,
    };
    let request = verifier.identity();
    console(&storage, &["root@example.com"], verifier)
        .provision(request)
        .await
        .expect("provision succeeds");
    let stored = storage
        .find_member(&UserId::new("u6"))
        .await
        .expect("member lookup")
        .expect("member");
    // The stub directory answers "Stub User"; the claim email is the fallback.
    assert_eq!(
        stored.display_name(),
        "root@example.com",
        "case=claim email names the member"
    );
}

#[tokio::test]
async fn reported_requests_reach_the_live_request_views() {
    let storage = InMemoryStorage::new();
    let (core, console) = wired(&storage);
    let report = serde_json::from_value(serde_json::json!({
        "record": {
            "id": "ur-live-1",
            "timestamp_unix_ms": NOW * 1_000,
            "user_id": "user-1",
            "downstream_key_id": "key-1",
            "upstream_key_id": "uk-1",
            "session_id": "sess",
            "provider": "zen",
            "protocol": "messages",
            "model": "muse-large",
            "status": "completed",
            "total_ms": 900,
            "request_body": "traced prompt"
        }
    }))
    .expect("report shape");
    core.report(report).await.expect("report accepted");
    let row = console
        .request_by_id(admin(), "ur-live-1".to_owned())
        .await
        .expect("lookup")
        .expect("live row");
    assert_eq!(row.upstream_key_id, "uk-1", "case=live metadata");
    assert_eq!(
        row.request_body.as_deref(),
        Some("traced prompt"),
        "case=trace body"
    );
}

#[tokio::test]
async fn pool_page_renders_last_known_state_and_mutations_wait_for_sync() {
    let storage = InMemoryStorage::new();
    let key = KeyId::new("uk-a");
    storage
        .upsert_upstream_key(&StoredUpstreamKey::new(
            key.clone(),
            UpstreamKeySecret::new("oc_sk_alpha0000000000000".to_owned()),
            true,
            1,
        ))
        .await
        .expect("seed key");
    let (core, console) = wired(&storage);
    core.sync(Default::default()).await.expect("sync round");
    let view = console.pool_view(admin()).await.expect("pool view");
    assert!(view.last_known, "case=last-known");
    assert_eq!(view.active, 1, "case=synced key active");

    console
        .set_pool_key_enabled(admin(), key.clone(), false)
        .await
        .expect("disable persists");
    console
        .pool_key_meter_refresh(admin(), key)
        .await
        .expect("refresh requested");
    let response = core.sync(Default::default()).await.expect("next round");
    assert!(!response.keys()[0].enabled(), "case=disable propagates");
    assert_eq!(
        response.meter_refresh(),
        ["uk-a"],
        "case=refresh rides sync"
    );
    let view = console.pool_view(admin()).await.expect("pool view");
    assert_eq!(view.rows[0].lifecycle, KeyLifecycle::Disabled, "case=row");
    assert_eq!(
        view.rows[0].disabled_reason,
        Some(DisableReason::Manual),
        "case=manual cause"
    );
}
