//! Provisioning authorization: only bootstrap configuration grants admin.

use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_storage_contract::AccountStore;
use ocp_storage_inmem::InMemoryStorage;

use crate::{ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, provision_member};

/// Claims carry a valid email in these cases, so the directory stays unused.
struct NoDirectory;

impl IdentityDirectory for NoDirectory {
    async fn profile(&self, _subject: &str) -> Result<IdentityProfile, ConsoleError> {
        Err(ConsoleError::Backend)
    }
    async fn revoke_session(&self, _session_id: &str) -> Result<(), ConsoleError> {
        Ok(())
    }
}

async fn provision(storage: &InMemoryStorage, user: &str, email: &str, claim: Role) -> Member {
    let identity = ConsoleIdentity::new(UserId::new(user), claim, "sess-1".to_owned())
        .with_email(Some(email.to_owned()));
    let roots = ["root@example.com".to_owned()];
    provision_member(storage, &NoDirectory, &roots, &identity)
        .await
        .expect("claims suffice")
}

#[tokio::test]
async fn only_the_bootstrap_email_grants_admin() {
    let storage = InMemoryStorage::new();
    let root = provision(&storage, "root", "ROOT@EXAMPLE.COM", Role::Member).await;
    assert_eq!(root.role(), Role::Admin, "case=bootstrap case-insensitive");
    assert!(root.enabled(), "case=bootstrap enabled");
    assert_eq!(
        root.display_name(),
        "ROOT@EXAMPLE.COM",
        "case=name fallback"
    );

    // An admin role on the verified identity is evidence of nothing here.
    let other = provision(&storage, "other", "other@example.com", Role::Admin).await;
    assert_eq!(other.role(), Role::Member, "case=claimed admin ignored");
    assert!(!other.enabled(), "case=non-bootstrap disabled");
    let again = provision(&storage, "other", "other@example.com", Role::Admin).await;
    assert_eq!(again.role(), Role::Member, "case=refresh grants nothing");

    let kept = provision(&storage, "root", "other@example.com", Role::Member).await;
    assert_eq!(kept.role(), Role::Admin, "case=admin never demoted");
}

#[tokio::test]
async fn provisioning_upgrade_changes_only_the_stored_role() {
    for enabled in [true, false] {
        let storage = InMemoryStorage::new();
        let stored = Member::new(
            UserId::new("late-admin"),
            "clerk-late".to_owned(),
            "root@example.com".to_owned(),
            "Stored Name".to_owned(),
            Role::Member,
            enabled,
            None,
        )
        .expect("valid member")
        .with_trace_enabled(true);
        storage.upsert_member(&stored).await.expect("seed");
        provision(&storage, "late-admin", "root@example.com", Role::Member).await;
        let member = storage
            .find_member(&UserId::new("late-admin"))
            .await
            .expect("find")
            .expect("member");
        assert_eq!(member.role(), Role::Admin, "case=upgraded");
        assert_eq!(member.enabled(), enabled, "case=enablement-untouched");
        assert_eq!(member.display_name(), "Stored Name", "case=profile");
        assert!(member.trace_enabled(), "case=trace-untouched");
    }
}
