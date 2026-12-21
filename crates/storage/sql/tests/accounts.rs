//! AccountStore contract tests for the SQL adapter.
#![cfg(feature = "sqlite")]

mod util;

use ocp_kernel_accounts::{TokenStatus, UserId};
use util::{member, secret, token};

use ocp_storage_contract::AccountStore;

#[tokio::test]
async fn find_token_returns_none_for_unknown_hash() {
    let storage = util::storage().await;
    let unknown = ocp_kernel_accounts::hash_token(
        &ocp_kernel_accounts::PlaintextToken::new(secret('z')).expect("shape valid"),
    );
    let found = storage.find_token(&unknown).await.expect("lookup succeeds");
    assert!(found.is_none());
}

#[tokio::test]
async fn upserted_member_and_token_are_found_by_hash() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");
    let plaintext_secret = secret('a');
    let tok = token("tok-1", &owner, &plaintext_secret);
    let hash = *tok.hash();
    storage.create_token(&tok).await.expect("create token");

    let found = storage
        .find_token(&hash)
        .await
        .expect("lookup succeeds")
        .expect("token exists");
    assert_eq!(found.0.id().as_str(), "alice");
    assert_eq!(found.1.id().as_str(), "tok-1");
    assert_eq!(found.1.status(), TokenStatus::Active);
}

#[tokio::test]
async fn find_token_returns_none_when_member_disabled() {
    let storage = util::storage().await;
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
    storage
        .upsert_member(&disabled)
        .await
        .expect("upsert member");
    let tok = token("tok-b", &owner, &secret('b'));
    let hash = *tok.hash();
    storage.create_token(&tok).await.expect("create token");

    let found = storage.find_token(&hash).await.expect("lookup succeeds");
    assert!(found.is_none(), "disabled member must not be returned");
}

#[tokio::test]
async fn find_token_returns_none_when_owner_missing() {
    let storage = util::storage().await;
    let owner = UserId::new("ghost");
    let tok = token("tok-g", &owner, &secret('g'));
    let hash = *tok.hash();
    storage.create_token(&tok).await.expect("create token");
    let found = storage.find_token(&hash).await.expect("lookup succeeds");
    assert!(found.is_none(), "token without member never authenticates");
}

#[tokio::test]
async fn create_token_conflicts_on_duplicate_id() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");
    let first = token("tok-1", &owner, &secret('a'));
    let second = token("tok-1", &owner, &secret('b'));
    storage.create_token(&first).await.expect("first insert");
    let error = storage
        .create_token(&second)
        .await
        .expect_err("duplicate id conflicts");
    assert_eq!(error, ocp_storage_contract::StorageError::Conflict);
}

#[tokio::test]
async fn revoke_token_marks_status_revoked() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");
    let tok = token("tok-1", &owner, &secret('a'));
    let id = tok.id().clone();
    let hash = *tok.hash();
    storage.create_token(&tok).await.expect("create token");
    storage.revoke_token(&id).await.expect("revoke");

    let found = storage
        .find_token(&hash)
        .await
        .expect("lookup succeeds")
        .expect("token metadata still visible");
    assert_eq!(found.1.status(), TokenStatus::Revoked);
}

#[tokio::test]
async fn revoke_unknown_token_is_not_found() {
    let storage = util::storage().await;
    let error = storage
        .revoke_token(&ocp_kernel_accounts::DownstreamKeyId::new("nope"))
        .await
        .expect_err("missing token");
    assert_eq!(error, ocp_storage_contract::StorageError::NotFound);
}

#[tokio::test]
async fn touch_token_updates_last_used() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");
    let tok = token("tok-1", &owner, &secret('a'));
    let id = tok.id().clone();
    storage.create_token(&tok).await.expect("create token");
    storage.touch_token(&id, 4_200).await.expect("touch");

    let tokens = storage.list_tokens(&owner).await.expect("list");
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].last_used_at_unix(), Some(4_200));
}

#[tokio::test]
async fn list_tokens_returns_only_owner_tokens() {
    let storage = util::storage().await;
    let alice = UserId::new("alice");
    let bob = UserId::new("bob");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert");
    storage.upsert_member(&member("bob")).await.expect("upsert");
    storage
        .create_token(&token("tok-a2", &alice, &secret('c')))
        .await
        .expect("create");
    storage
        .create_token(&token("tok-a1", &alice, &secret('a')))
        .await
        .expect("create");
    storage
        .create_token(&token("tok-b1", &bob, &secret('b')))
        .await
        .expect("create");

    let alice_tokens = storage.list_tokens(&alice).await.expect("list");
    assert_eq!(alice_tokens.len(), 2);
    assert!(alice_tokens.iter().all(|t| t.owner().as_str() == "alice"));
    let ids: Vec<&str> = alice_tokens.iter().map(|t| t.id().as_str()).collect();
    assert_eq!(ids, vec!["tok-a1", "tok-a2"], "sorted by token id");
}

#[tokio::test]
async fn upsert_member_replaces_existing_identity() {
    let storage = util::storage().await;
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("first");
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
    storage.upsert_member(&updated).await.expect("replace");
    storage
        .create_token(&token("tok-1", &UserId::new("alice"), &secret('a')))
        .await
        .expect("create");
    let plaintext = ocp_kernel_accounts::PlaintextToken::new(secret('a')).expect("shape");
    let hash = ocp_kernel_accounts::hash_token(&plaintext);
    let found = storage
        .find_token(&hash)
        .await
        .expect("lookup")
        .expect("found");
    assert_eq!(found.0.display_name(), "Alice Renamed");
    assert_eq!(found.0.role(), ocp_kernel_accounts::Role::Admin);
}

#[tokio::test]
async fn find_member_returns_none_for_unknown_id() {
    let storage = util::storage().await;
    let found = storage
        .find_member(&UserId::new("ghost"))
        .await
        .expect("read succeeds");
    assert!(found.is_none());
}

#[tokio::test]
async fn find_member_roundtrips_all_fields() {
    let storage = util::storage().await;
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");
    let found = storage
        .find_member(&UserId::new("alice"))
        .await
        .expect("read succeeds")
        .expect("member exists");
    assert_eq!(found.id().as_str(), "alice");
    assert_eq!(found.clerk_subject(), "clerk_alice");
    assert_eq!(found.email(), "alice@example.com");
    assert_eq!(found.display_name(), "Member alice");
    assert!(found.enabled());
}

#[tokio::test]
async fn find_member_includes_disabled_members() {
    let storage = util::storage().await;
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
    storage
        .upsert_member(&disabled)
        .await
        .expect("upsert member");
    let found = storage
        .find_member(&UserId::new("bob"))
        .await
        .expect("read succeeds")
        .expect("disabled member is still readable");
    assert!(!found.enabled());
}

#[tokio::test]
async fn list_members_is_empty_before_any_upsert() {
    let storage = util::storage().await;
    let members = storage.list_members().await.expect("list succeeds");
    assert!(members.is_empty());
}

#[tokio::test]
async fn list_members_returns_all_in_deterministic_id_order() {
    let storage = util::storage().await;
    for id in ["carol", "alice", "bob"] {
        storage
            .upsert_member(&member(id))
            .await
            .expect("upsert member");
    }
    let members = storage.list_members().await.expect("list succeeds");
    let ids: Vec<&str> = members.iter().map(|m| m.id().as_str()).collect();
    assert_eq!(ids, vec!["alice", "bob", "carol"], "sorted by member id");
}

#[tokio::test]
async fn create_token_conflicts_on_duplicate_hash() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");
    let first = token("tok-1", &owner, &secret('a'));
    let second = token("tok-2", &owner, &secret('a'));
    storage.create_token(&first).await.expect("first insert");
    let error = storage
        .create_token(&second)
        .await
        .expect_err("duplicate hash conflicts");
    assert_eq!(error, ocp_storage_contract::StorageError::Conflict);
    let listed = storage.list_tokens(&owner).await.expect("list");
    assert_eq!(listed.len(), 1, "case=rejected_token_stores_nothing");
    assert_eq!(listed[0].id().as_str(), "tok-1");
}

#[tokio::test]
async fn replace_token_atomically_revokes_old_and_inserts_new() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");

    let old_tok = token("tok-1", &owner, &secret('a'));
    let new_tok = token("tok-2", &owner, &secret('b'));
    storage.create_token(&old_tok).await.expect("seed old");

    storage
        .replace_token(old_tok.id(), &new_tok)
        .await
        .expect("replace succeeds");

    let old_found = storage
        .find_token(old_tok.hash())
        .await
        .expect("find old")
        .expect("old metadata still visible");
    assert_eq!(old_found.1.status(), TokenStatus::Revoked);

    let new_found = storage
        .find_token(new_tok.hash())
        .await
        .expect("find new")
        .expect("new token present");
    assert_eq!(new_found.1.id().as_str(), "tok-2");
    assert_eq!(new_found.1.status(), TokenStatus::Active);
}

#[tokio::test]
async fn replace_token_rejects_already_revoked_missing_and_colliding_without_mutation() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");

    let missing_new = token("tok-new", &owner, &secret('z'));
    let missing_err = storage
        .replace_token(
            &ocp_kernel_accounts::DownstreamKeyId::new("ghost"),
            &missing_new,
        )
        .await
        .expect_err("missing old token fails");
    assert_eq!(missing_err, ocp_storage_contract::StorageError::NotFound);

    let active = token("tok-active", &owner, &secret('a'));
    let other = token("tok-other", &owner, &secret('b'));
    storage.create_token(&active).await.expect("seed active");
    storage.create_token(&other).await.expect("seed other");

    // Collision on id/hash must conflict and leave `tok-active` active.
    let colliding = token("tok-other", &owner, &secret('c'));
    let collision_err = storage
        .replace_token(active.id(), &colliding)
        .await
        .expect_err("colliding new token conflicts");
    assert_eq!(collision_err, ocp_storage_contract::StorageError::Conflict);
    let still_active = storage
        .find_token(active.hash())
        .await
        .expect("find active")
        .expect("active still exists");
    assert_eq!(still_active.1.status(), TokenStatus::Active);

    // Replacing an already-revoked token must conflict.
    storage
        .revoke_token(active.id())
        .await
        .expect("revoke active");
    let fresh = token("tok-fresh", &owner, &secret('d'));
    let revoked_err = storage
        .replace_token(active.id(), &fresh)
        .await
        .expect_err("already revoked conflicts");
    assert_eq!(revoked_err, ocp_storage_contract::StorageError::Conflict);
    assert!(
        storage
            .find_token(fresh.hash())
            .await
            .expect("find fresh")
            .is_none(),
        "rejected replacement must not insert new token"
    );
}

#[tokio::test]
async fn set_member_and_token_trace_enabled_toggles_and_preserves() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    let tok = token("tok-1", &owner, &secret('a'));
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");
    storage.create_token(&tok).await.expect("create token");

    assert!(
        !storage
            .find_member(&owner)
            .await
            .unwrap()
            .unwrap()
            .trace_enabled()
    );
    assert!(!storage.list_tokens(&owner).await.unwrap()[0].trace_enabled());

    storage
        .set_member_trace_enabled(&owner, true)
        .await
        .expect("enable member trace");
    storage
        .set_token_trace_enabled(tok.id(), true)
        .await
        .expect("enable token trace");

    let (found_member, found_tok) = storage
        .find_token(tok.hash())
        .await
        .unwrap()
        .expect("token found");
    assert!(found_member.trace_enabled());
    assert!(found_tok.trace_enabled());

    storage.touch_token(tok.id(), 2_000).await.expect("touch");
    storage.revoke_token(tok.id()).await.expect("revoke");
    assert!(storage.list_tokens(&owner).await.unwrap()[0].trace_enabled());

    let err_member = storage
        .set_member_trace_enabled(&UserId::new("ghost"), true)
        .await;
    assert_eq!(
        err_member,
        Err(ocp_storage_contract::StorageError::NotFound)
    );
    let err_token = storage
        .set_token_trace_enabled(&ocp_kernel_accounts::DownstreamKeyId::new("ghost"), true)
        .await;
    assert_eq!(err_token, Err(ocp_storage_contract::StorageError::NotFound));
}

#[tokio::test]
async fn set_member_role_and_enabled_toggle_and_preserve() {
    let storage = util::storage().await;
    let owner = UserId::new("alice");
    storage
        .upsert_member(&member("alice"))
        .await
        .expect("upsert member");

    storage
        .set_member_role(&owner, ocp_kernel_accounts::Role::Admin)
        .await
        .expect("grant admin");
    storage
        .set_member_enabled(&owner, false)
        .await
        .expect("disable member");

    let stored = storage.find_member(&owner).await.unwrap().expect("member");
    assert_eq!(stored.role(), ocp_kernel_accounts::Role::Admin);
    assert!(!stored.enabled());

    let ghost_role = storage
        .set_member_role(&UserId::new("ghost"), ocp_kernel_accounts::Role::Admin)
        .await;
    assert_eq!(
        ghost_role,
        Err(ocp_storage_contract::StorageError::NotFound)
    );
    let ghost_enabled = storage
        .set_member_enabled(&UserId::new("ghost"), true)
        .await;
    assert_eq!(
        ghost_enabled,
        Err(ocp_storage_contract::StorageError::NotFound)
    );
}
