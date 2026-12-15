//! Integration-flavored service tests over the real in-memory storage.

use ocp_kernel_accounts::{
    DownstreamKeyId, PlaintextToken, TokenName, TokenStatus, UserId, hash_token, valid_token_shape,
    verify_token,
};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::AccountStore;

use crate::error::AdminError;
use crate::service::MAX_ACTIVE_TOKENS_PER_MEMBER;
use crate::testsupport::{FIXED_NOW_SECS, block_on, service};

fn owner() -> UserId {
    UserId::new("user-alice")
}

fn token_name(name: &str) -> TokenName {
    TokenName::new(name).expect("test name is valid")
}

#[test]
fn created_token_plaintext_has_spec_shape() {
    let service = service();
    let creation = block_on(service.create_user_token(&owner(), token_name("laptop")))
        .expect("creation succeeds");
    let plaintext = creation.plaintext().expose();
    assert!(
        valid_token_shape(plaintext),
        "plaintext must be ocp_ plus 32 lowercase alnum"
    );
    assert_eq!(plaintext.len(), 36);
}

#[test]
fn created_token_stores_sha256_hash_not_plaintext() {
    let service = service();
    let creation = block_on(service.create_user_token(&owner(), token_name("laptop")))
        .expect("creation succeeds");
    let stored = creation.metadata();
    assert_eq!(
        stored.hash().as_bytes(),
        hash_token(creation.plaintext()).as_bytes(),
        "stored hash must be sha256 of the plaintext"
    );
    assert!(verify_token(creation.plaintext(), stored.hash()));
    let wrong = PlaintextToken::new(format!("ocp_{}", "0".repeat(32))).expect("shape valid");
    assert!(
        !verify_token(&wrong, stored.hash()),
        "a different plaintext must not verify"
    );
}

#[test]
fn created_token_is_findable_by_hash_in_storage() {
    let service = service();
    block_on(
        service
            .storage()
            .upsert_member(&member_fixture("user-alice")),
    )
    .expect("member upsert");
    let creation = block_on(service.create_user_token(&owner(), token_name("laptop")))
        .expect("creation succeeds");
    let found = block_on(service.storage().find_token(creation.metadata().hash()))
        .expect("lookup succeeds")
        .expect("token resolves by hash");
    assert_eq!(found.1.id(), creation.metadata().id());
    assert_eq!(found.1.status(), TokenStatus::Active);
    assert_eq!(found.0.id(), &owner(), "lookup resolves the owning member");
}

fn member_fixture(id: &str) -> ocp_kernel_accounts::Member {
    ocp_kernel_accounts::Member::new(
        UserId::new(id),
        format!("clerk_{id}"),
        format!("{id}@example.com"),
        format!("Member {id}"),
        ocp_kernel_accounts::Role::Member,
        true,
        None,
    )
    .expect("fixture member is valid")
}

#[test]
fn list_keys_shows_masked_metadata_only() {
    let service = service();
    let creation = block_on(service.create_user_token(&owner(), token_name("laptop")))
        .expect("creation succeeds");
    let plaintext = creation.plaintext().expose().to_owned();
    let keys = block_on(service.list_downstream_keys(&owner())).expect("list succeeds");
    assert_eq!(keys.len(), 1);
    let key = &keys[0];
    assert_eq!(key.masked(), "ocp_…");
    assert_eq!(key.name(), "laptop");
    assert_eq!(key.status(), TokenStatus::Active);
    assert_eq!(key.created_at_unix(), FIXED_NOW_SECS);
    let debug_form = format!("{} {} {}", key.id().as_str(), key.name(), key.masked());
    assert!(
        !debug_form.contains(&plaintext),
        "listings must never carry plaintext material"
    );
}

#[test]
fn revoked_token_reports_revoked_status_on_lookup() {
    let service = service();
    block_on(
        service
            .storage()
            .upsert_member(&member_fixture("user-alice")),
    )
    .expect("member upsert");
    let creation = block_on(service.create_user_token(&owner(), token_name("laptop")))
        .expect("creation succeeds");
    let id = creation.metadata().id().clone();
    block_on(service.revoke_downstream_key(&id)).expect("revocation succeeds");
    // Storage contract: revoke_token flips status so new requests reject
    // immediately; the hash lookup still returns the metadata for audit.
    let found = block_on(service.storage().find_token(creation.metadata().hash()))
        .expect("lookup succeeds")
        .expect("token metadata still present");
    assert_eq!(
        found.1.status(),
        TokenStatus::Revoked,
        "revoked tokens must surface Revoked status to authentication"
    );
    let keys = block_on(service.list_downstream_keys(&owner())).expect("list succeeds");
    assert_eq!(keys[0].status(), TokenStatus::Revoked);
}

#[test]
fn revoke_unknown_key_is_not_found() {
    let service = service();
    let error = block_on(service.revoke_downstream_key(&DownstreamKeyId::new("missing")))
        .expect_err("unknown key must fail");
    assert_eq!(error, AdminError::NotFound("downstream key"));
    assert_eq!(error.status(), 404);
    assert_eq!(error.code(), "admin_not_found");
}

#[test]
fn member_active_token_limit_is_enforced() {
    let service = service();
    for index in 0..MAX_ACTIVE_TOKENS_PER_MEMBER {
        block_on(service.create_user_token(&owner(), token_name(&format!("t{index}"))))
            .expect("creation within limit succeeds");
    }
    let error = block_on(service.create_user_token(&owner(), token_name("overflow")))
        .expect_err("creation beyond the limit must fail");
    assert!(matches!(error, AdminError::Conflict(_)), "case=limit");
    // Revoking one token frees a slot.
    let keys = block_on(service.list_downstream_keys(&owner())).expect("list succeeds");
    block_on(service.revoke_downstream_key(keys[0].id())).expect("revoke");
    block_on(service.create_user_token(&owner(), token_name("after-revoke")))
        .expect("creation after revoke succeeds");
}

#[test]
fn upstream_key_shape_is_validated_on_add() {
    let service = service();
    let error = block_on(service.add_upstream_key("oc_sk_short")).expect_err("short key fails");
    assert!(matches!(error, AdminError::InvalidInput(_)), "case=shape");
    assert_eq!(error.status(), 400);
    block_on(service.add_upstream_key("oc_sk_abcdefghijklmnop")).expect("valid shape accepted");
}

#[test]
fn upstream_key_lifecycle_disable_enable() {
    let service = service();
    let added = block_on(service.add_upstream_key("oc_sk_abcdefghijklmnop")).expect("add");
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert_eq!(keys.len(), 1);
    assert!(keys[0].enabled(), "keys start enabled");
    assert_eq!(keys[0].created_at_unix(), FIXED_NOW_SECS);

    block_on(service.set_upstream_key_enabled(added.id(), false)).expect("disable");
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert!(!keys[0].enabled(), "disable persists");

    block_on(service.set_upstream_key_enabled(added.id(), true)).expect("enable");
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert!(keys[0].enabled(), "enable persists");
}

#[test]
fn upstream_key_toggle_unknown_key_is_not_found() {
    let service = service();
    let error = block_on(service.set_upstream_key_enabled(&KeyId::new("missing"), false))
        .expect_err("unknown key must fail");
    assert_eq!(error, AdminError::NotFound("upstream key"));
}

#[test]
fn upstream_key_toggle_propagates_to_pool() {
    let spy = crate::testsupport::SpyPoolInspector::new(Vec::new());
    let calls = spy.enabled_calls();
    let service = service_with_pool(Box::new(spy));
    let added = block_on(service.add_upstream_key("oc_sk_abcdefghijklmnop")).expect("add");
    block_on(service.set_upstream_key_enabled(added.id(), false)).expect("disable");
    block_on(service.set_upstream_key_enabled(added.id(), true)).expect("enable");
    let recorded = calls.lock().expect("spy lock").clone();
    assert_eq!(
        recorded,
        vec![(added.id().clone(), false), (added.id().clone(), true),],
        "operator enablement propagates to the live pool in order"
    );
}

fn service_with_pool(
    pool: Box<dyn crate::inspect::PoolInspector>,
) -> crate::service::AdminService<ocp_storage_inmem::InMemoryStorage> {
    crate::service::AdminService::new(
        ocp_storage_inmem::InMemoryStorage::new(),
        pool,
        crate::testsupport::varying_randomness(),
        crate::testsupport::fixed_clock(),
    )
}

#[test]
fn member_toggle_preserves_identity_and_drops_authentication() {
    let service = service();
    block_on(
        service
            .storage()
            .upsert_member(&member_fixture("user-alice")),
    )
    .expect("member upsert");
    let creation = block_on(service.create_user_token(&owner(), token_name("laptop")))
        .expect("creation succeeds");
    let hash = *creation.metadata().hash();

    block_on(service.set_member_enabled(&owner(), false)).expect("disable succeeds");
    let member = block_on(service.read_member(&owner())).expect("read succeeds");
    assert!(!member.enabled());
    assert_eq!(
        member.email(),
        "user-alice@example.com",
        "identity preserved"
    );
    assert_eq!(member.clerk_subject(), "clerk_user-alice");
    assert_eq!(member.display_name(), "Member user-alice");
    assert!(
        block_on(service.storage().find_token(&hash))
            .expect("lookup succeeds")
            .is_none(),
        "disabled member no longer authenticates"
    );

    block_on(service.set_member_enabled(&owner(), true)).expect("enable succeeds");
    assert!(
        block_on(service.storage().find_token(&hash))
            .expect("lookup succeeds")
            .is_some(),
        "re-enabled member authenticates again"
    );

    let missing = block_on(service.set_member_enabled(&UserId::new("ghost"), false))
        .expect_err("unknown member");
    assert_eq!(missing, AdminError::NotFound("member"));
}
