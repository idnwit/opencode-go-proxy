//! AccountStore contract tests for the in-memory adapter.

mod util;

use ocp_kernel_accounts::{TokenStatus, UserId};
use ocp_storage_inmem::InMemoryStorage;
use util::{block_on, member, secret, token};

use ocp_storage_contract::AccountStore;

#[test]
fn find_token_returns_none_for_unknown_hash() {
    let storage = InMemoryStorage::new();
    let unknown = ocp_kernel_accounts::hash_token(
        &ocp_kernel_accounts::PlaintextToken::new(secret('z')).expect("shape valid"),
    );
    let found = block_on(storage.find_token(&unknown)).expect("lookup succeeds");
    assert!(found.is_none());
}

#[test]
fn upserted_member_and_token_are_found_by_hash() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");
    let plaintext_secret = secret('a');
    let tok = token("tok-1", &owner, &plaintext_secret);
    let hash = *tok.hash();
    block_on(storage.create_token(&tok)).expect("create token");

    let found = block_on(storage.find_token(&hash))
        .expect("lookup succeeds")
        .expect("token exists");
    assert_eq!(found.0.id().as_str(), "alice");
    assert_eq!(found.1.id().as_str(), "tok-1");
    assert_eq!(found.1.status(), TokenStatus::Active);
}

#[test]
fn find_token_returns_none_when_member_disabled() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("bob");
    let mut disabled = member("bob");
    // A member constructed with enabled=false must not authenticate.
    disabled = ocp_kernel_accounts::Member::new(
        disabled.id().clone(),
        disabled.clerk_subject().to_owned(),
        disabled.email().to_owned(),
        disabled.display_name().to_owned(),
        disabled.role(),
        false,
        None,
    )
    .expect("valid member");
    block_on(storage.upsert_member(&disabled)).expect("upsert member");
    let tok = token("tok-b", &owner, &secret('b'));
    let hash = *tok.hash();
    block_on(storage.create_token(&tok)).expect("create token");

    let found = block_on(storage.find_token(&hash)).expect("lookup succeeds");
    assert!(found.is_none(), "disabled member must not be returned");
}

#[test]
fn find_token_returns_none_when_owner_missing() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("ghost");
    let tok = token("tok-g", &owner, &secret('g'));
    let hash = *tok.hash();
    block_on(storage.create_token(&tok)).expect("create token");
    let found = block_on(storage.find_token(&hash)).expect("lookup succeeds");
    assert!(found.is_none(), "token without member never authenticates");
}

#[test]
fn create_token_conflicts_on_duplicate_id() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");
    let first = token("tok-1", &owner, &secret('a'));
    let second = token("tok-1", &owner, &secret('b'));
    block_on(storage.create_token(&first)).expect("first insert");
    let error = block_on(storage.create_token(&second)).expect_err("duplicate id conflicts");
    assert_eq!(error, ocp_storage_contract::StorageError::Conflict);
}

#[test]
fn revoke_token_marks_status_revoked() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");
    let tok = token("tok-1", &owner, &secret('a'));
    let id = tok.id().clone();
    let hash = *tok.hash();
    block_on(storage.create_token(&tok)).expect("create token");
    block_on(storage.revoke_token(&id)).expect("revoke");

    let found = block_on(storage.find_token(&hash))
        .expect("lookup succeeds")
        .expect("token metadata still visible");
    assert_eq!(found.1.status(), TokenStatus::Revoked);
}

#[test]
fn revoke_unknown_token_is_not_found() {
    let storage = InMemoryStorage::new();
    let error = block_on(storage.revoke_token(&ocp_kernel_accounts::DownstreamKeyId::new("nope")))
        .expect_err("missing token");
    assert_eq!(error, ocp_storage_contract::StorageError::NotFound);
}

#[test]
fn touch_token_updates_last_used() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");
    let tok = token("tok-1", &owner, &secret('a'));
    let id = tok.id().clone();
    block_on(storage.create_token(&tok)).expect("create token");
    block_on(storage.touch_token(&id, 4_200)).expect("touch");

    let tokens = block_on(storage.list_tokens(&owner)).expect("list");
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].last_used_at_unix(), Some(4_200));
}

#[test]
fn list_tokens_returns_only_owner_tokens() {
    let storage = InMemoryStorage::new();
    let alice = UserId::new("alice");
    let bob = UserId::new("bob");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert");
    block_on(storage.upsert_member(&member("bob"))).expect("upsert");
    block_on(storage.create_token(&token("tok-a1", &alice, &secret('a')))).expect("create");
    block_on(storage.create_token(&token("tok-a2", &alice, &secret('c')))).expect("create");
    block_on(storage.create_token(&token("tok-b1", &bob, &secret('b')))).expect("create");

    let alice_tokens = block_on(storage.list_tokens(&alice)).expect("list");
    assert_eq!(alice_tokens.len(), 2);
    assert!(alice_tokens.iter().all(|t| t.owner().as_str() == "alice"));
}

#[test]
fn upsert_member_replaces_existing_identity() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_member(&member("alice"))).expect("first");
    let updated = ocp_kernel_accounts::Member::new(
        UserId::new("alice"),
        "clerk_alice".to_owned(),
        "alice@example.com".to_owned(),
        "Alice Renamed".to_owned(),
        ocp_kernel_accounts::Role::Admin,
        true,
        None,
    )
    .expect("valid");
    block_on(storage.upsert_member(&updated)).expect("replace");
    block_on(storage.create_token(&token("tok-1", &UserId::new("alice"), &secret('a'))))
        .expect("create");
    let plaintext = ocp_kernel_accounts::PlaintextToken::new(secret('a')).expect("shape");
    let hash = ocp_kernel_accounts::hash_token(&plaintext);
    let found = block_on(storage.find_token(&hash))
        .expect("lookup")
        .expect("found");
    assert_eq!(found.0.display_name(), "Alice Renamed");
    assert_eq!(found.0.role(), ocp_kernel_accounts::Role::Admin);
}

#[test]
fn find_member_returns_none_for_unknown_id() {
    let storage = InMemoryStorage::new();
    let found = block_on(storage.find_member(&UserId::new("ghost"))).expect("read succeeds");
    assert!(found.is_none());
}

#[test]
fn find_member_roundtrips_all_fields() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");
    let found = block_on(storage.find_member(&UserId::new("alice")))
        .expect("read succeeds")
        .expect("member exists");
    assert_eq!(found.id().as_str(), "alice");
    assert_eq!(found.clerk_subject(), "clerk_alice");
    assert_eq!(found.email(), "alice@example.com");
    assert_eq!(found.display_name(), "Member alice");
    assert!(found.enabled());
}

#[test]
fn find_member_includes_disabled_members() {
    let storage = InMemoryStorage::new();
    let disabled = ocp_kernel_accounts::Member::new(
        UserId::new("bob"),
        "clerk_bob".to_owned(),
        "bob@example.com".to_owned(),
        "Member bob".to_owned(),
        ocp_kernel_accounts::Role::Member,
        false,
        None,
    )
    .expect("valid member");
    block_on(storage.upsert_member(&disabled)).expect("upsert member");
    let found = block_on(storage.find_member(&UserId::new("bob")))
        .expect("read succeeds")
        .expect("disabled member is still readable");
    assert!(!found.enabled());
}

#[test]
fn list_members_is_empty_before_any_upsert() {
    let storage = InMemoryStorage::new();
    let members = block_on(storage.list_members()).expect("list succeeds");
    assert!(members.is_empty());
}

#[test]
fn list_members_returns_all_in_deterministic_id_order() {
    let storage = InMemoryStorage::new();
    for id in ["carol", "alice", "bob"] {
        block_on(storage.upsert_member(&member(id))).expect("upsert member");
    }
    let members = block_on(storage.list_members()).expect("list succeeds");
    let ids: Vec<&str> = members.iter().map(|m| m.id().as_str()).collect();
    assert_eq!(ids, vec!["alice", "bob", "carol"], "sorted by member id");
}

#[test]
fn replace_token_atomically_revokes_old_and_inserts_new() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");

    let old_tok = token("tok-1", &owner, &secret('a'));
    let new_tok = token("tok-2", &owner, &secret('b'));
    block_on(storage.create_token(&old_tok)).expect("seed old");

    block_on(storage.replace_token(old_tok.id(), &new_tok)).expect("replace succeeds");

    let old_found = block_on(storage.find_token(old_tok.hash()))
        .expect("find old")
        .expect("old metadata still visible");
    assert_eq!(old_found.1.status(), TokenStatus::Revoked);

    let new_found = block_on(storage.find_token(new_tok.hash()))
        .expect("find new")
        .expect("new token present");
    assert_eq!(new_found.1.id().as_str(), "tok-2");
    assert_eq!(new_found.1.status(), TokenStatus::Active);
}

#[test]
fn replace_token_rejects_already_revoked_missing_and_colliding_without_mutation() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");

    let missing_new = token("tok-new", &owner, &secret('z'));
    let missing_err = block_on(storage.replace_token(
        &ocp_kernel_accounts::DownstreamKeyId::new("ghost"),
        &missing_new,
    ))
    .expect_err("missing old token fails");
    assert_eq!(missing_err, ocp_storage_contract::StorageError::NotFound);

    let active = token("tok-active", &owner, &secret('a'));
    let other = token("tok-other", &owner, &secret('b'));
    block_on(storage.create_token(&active)).expect("seed active");
    block_on(storage.create_token(&other)).expect("seed other");

    let colliding = token("tok-other", &owner, &secret('c'));
    let collision_err = block_on(storage.replace_token(active.id(), &colliding))
        .expect_err("colliding new token conflicts");
    assert_eq!(collision_err, ocp_storage_contract::StorageError::Conflict);
    let still_active = block_on(storage.find_token(active.hash()))
        .expect("find active")
        .expect("active still exists");
    assert_eq!(still_active.1.status(), TokenStatus::Active);

    block_on(storage.revoke_token(active.id())).expect("revoke active");
    let fresh = token("tok-fresh", &owner, &secret('d'));
    let revoked_err = block_on(storage.replace_token(active.id(), &fresh))
        .expect_err("already revoked conflicts");
    assert_eq!(revoked_err, ocp_storage_contract::StorageError::Conflict);
    assert!(
        block_on(storage.find_token(fresh.hash()))
            .expect("find fresh")
            .is_none(),
        "rejected replacement must not insert new token"
    );
}

#[test]
fn set_member_and_token_trace_enabled_toggles_and_preserves() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    let tok = token("tok-1", &owner, &secret('a'));
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");
    block_on(storage.create_token(&tok)).expect("create token");

    assert!(
        !block_on(storage.find_member(&owner))
            .unwrap()
            .unwrap()
            .trace_enabled()
    );
    assert!(!block_on(storage.list_tokens(&owner)).unwrap()[0].trace_enabled());

    block_on(storage.set_member_trace_enabled(&owner, true)).expect("enable member trace");
    block_on(storage.set_token_trace_enabled(tok.id(), true)).expect("enable token trace");

    let (found_member, found_tok) = block_on(storage.find_token(tok.hash()))
        .unwrap()
        .expect("token found");
    assert!(found_member.trace_enabled());
    assert!(found_tok.trace_enabled());

    // Preserved across touch_token and revoke_token.
    block_on(storage.touch_token(tok.id(), 2_000)).expect("touch");
    block_on(storage.revoke_token(tok.id())).expect("revoke");
    assert!(block_on(storage.list_tokens(&owner)).unwrap()[0].trace_enabled());

    let err_member = block_on(storage.set_member_trace_enabled(&UserId::new("ghost"), true));
    assert_eq!(
        err_member,
        Err(ocp_storage_contract::StorageError::NotFound)
    );
    let err_token = block_on(
        storage.set_token_trace_enabled(&ocp_kernel_accounts::DownstreamKeyId::new("ghost"), true),
    );
    assert_eq!(err_token, Err(ocp_storage_contract::StorageError::NotFound));
}

#[test]
fn set_member_role_and_enabled_toggle_and_preserve() {
    let storage = InMemoryStorage::new();
    let owner = UserId::new("alice");
    block_on(storage.upsert_member(&member("alice"))).expect("upsert member");

    block_on(storage.set_member_role(&owner, ocp_kernel_accounts::Role::Admin))
        .expect("grant admin");
    block_on(storage.set_member_enabled(&owner, false)).expect("disable member");

    let stored = block_on(storage.find_member(&owner))
        .unwrap()
        .expect("member");
    assert_eq!(stored.role(), ocp_kernel_accounts::Role::Admin);
    assert!(!stored.enabled());

    let ghost_role =
        block_on(storage.set_member_role(&UserId::new("ghost"), ocp_kernel_accounts::Role::Admin));
    assert_eq!(
        ghost_role,
        Err(ocp_storage_contract::StorageError::NotFound)
    );
    let ghost_enabled = block_on(storage.set_member_enabled(&UserId::new("ghost"), true));
    assert_eq!(
        ghost_enabled,
        Err(ocp_storage_contract::StorageError::NotFound)
    );
}
