//! In-process console adapter tests: stored-role resolution, disabled
//! rejection, and directory fallback over the real account core.

use std::sync::Arc;

use ocp_account::{AccountCore, ClockSource, SharedRandomness};
use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, SessionToken,
    SessionVerdict, SessionVerifier,
};
use ocp_console_web::ConsoleOperations;
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_storage_contract::AccountStore;
use ocp_storage_inmem::InMemoryStorage;

use crate::local_ops::LocalConsole;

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

fn core_with_bootstrap(
    storage: InMemoryStorage,
    bootstrap: &[&str],
) -> Arc<AccountCore<InMemoryStorage>> {
    let randomness: SharedRandomness = Arc::new(|| [7u8; 32]);
    let clock: ClockSource = Arc::new(|| 1_700_100_000);
    let bootstrap = bootstrap.iter().map(|email| (*email).to_owned()).collect();
    Arc::new(AccountCore::new(storage, randomness, clock).with_bootstrap_admins(bootstrap))
}

#[tokio::test]
async fn provision_resolves_stored_role_instead_of_claim_role() {
    let storage = InMemoryStorage::new();
    let core = core_with_bootstrap(storage.clone(), &["root@example.com"]);

    // The claim says member, but bootstrap email resolution stores admin.
    let promoted = StubIdentity {
        user: "u1".to_owned(),
        email: Some("root@example.com".to_owned()),
        claim_role: Role::Member,
        org_role: None,
    };
    let promoted_request = promoted.identity();
    let promoted_claim = LocalConsole::new(Arc::clone(&core), promoted);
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
    let demoted_claim = LocalConsole::new(Arc::clone(&core), demoted);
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
    let org_admin = LocalConsole::new(Arc::clone(&core), org);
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
    let core = core_with_bootstrap(storage.clone(), &["root@example.com"]);
    let verifier = StubIdentity {
        user: "u1".to_owned(),
        email: Some("root@example.com".to_owned()),
        claim_role: Role::Member,
        org_role: None,
    };
    let request = verifier.identity();
    let console = LocalConsole::new(core, verifier);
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
    let core = core_with_bootstrap(storage.clone(), &["root@example.com"]);
    let verifier = StubIdentity {
        user: "u4".to_owned(),
        email: None,
        claim_role: Role::Member,
        org_role: None,
    };
    let request = verifier.identity();
    let console = LocalConsole::new(core, verifier);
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
