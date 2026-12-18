//! KeyPoolStore contract tests: upstream key records and enablement.
#![cfg(feature = "sqlite")]

mod util;

use ocp_kernel_keypool::{DisableReason, KeyId};
use ocp_storage_contract::{KeyPoolStore, StorageError, StoredUpstreamKey, UpstreamKeySecret};

fn key(id: &str, enabled: bool) -> StoredUpstreamKey {
    key_with(id, &format!("secret-{id}"), enabled)
}

fn key_with(id: &str, secret: &str, enabled: bool) -> StoredUpstreamKey {
    StoredUpstreamKey::new(
        KeyId::new(id),
        UpstreamKeySecret::new(secret.to_owned()),
        enabled,
        1_000,
    )
}

#[tokio::test]
async fn list_upstream_keys_is_empty_initially() {
    let storage = util::storage().await;
    assert!(storage.list_upstream_keys().await.expect("list").is_empty());
}

#[tokio::test]
async fn upserted_keys_list_in_deterministic_id_order() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("zulu", true))
        .await
        .expect("upsert");
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");
    storage
        .upsert_upstream_key(&key("mike", false))
        .await
        .expect("upsert");

    let keys = storage.list_upstream_keys().await.expect("list");
    let ids: Vec<&str> = keys.iter().map(|k| k.id().as_str()).collect();
    assert_eq!(ids, vec!["alpha", "mike", "zulu"], "sorted by key id");
    assert!(!keys[1].enabled(), "enabled state persists");
    assert_eq!(
        keys[0].secret().expose(),
        "secret-alpha",
        "secret material roundtrips"
    );
    assert_eq!(keys[0].created_at_unix(), 1_000);
}

#[tokio::test]
async fn upsert_replaces_existing_key_record() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");
    let replacement = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("rotated-secret".to_owned()),
        false,
        2_000,
    );
    storage
        .upsert_upstream_key(&replacement)
        .await
        .expect("replace");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].secret().expose(), "rotated-secret");
    assert!(!keys[0].enabled());
}

#[tokio::test]
async fn set_upstream_key_enabled_toggles_state() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");
    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), false, 4_000)
        .await
        .expect("disable");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(!keys[0].enabled());
    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), true, 5_000)
        .await
        .expect("enable");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(keys[0].enabled());
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        5_000,
        "case=last-enablement-recorded"
    );
    // Disabling does not erase the re-enable epoch recovery compares against.
    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), false, 6_000)
        .await
        .expect("disable again");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        5_000,
        "case=disable-preserves-last-enablement"
    );
}

#[tokio::test]
async fn duplicate_secret_under_a_different_id_conflicts_atomically() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");
    let duplicate = StoredUpstreamKey::new(
        KeyId::new("beta"),
        UpstreamKeySecret::new("secret-alpha".to_owned()),
        true,
        2_000,
    );
    let error = storage
        .upsert_upstream_key(&duplicate)
        .await
        .expect_err("same secret under a new id must conflict");
    assert_eq!(error, StorageError::Conflict, "case=conflict");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(keys.len(), 1, "case=rejected write stores nothing");

    // Re-upserting the same id with the same secret stays idempotent.
    let same = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("secret-alpha".to_owned()),
        false,
        3_000,
    );
    storage
        .upsert_upstream_key(&same)
        .await
        .expect("same id re-upsert");
}

#[tokio::test]
async fn set_enabled_on_unknown_key_is_not_found() {
    let storage = util::storage().await;
    let error = storage
        .set_upstream_key_enabled(&KeyId::new("ghost"), true, 5_000)
        .await
        .expect_err("missing key");
    assert_eq!(error, StorageError::NotFound);
}

#[tokio::test]
async fn disable_cause_tracks_operator_state_and_invalid_latch() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");

    // Operator disable records the manual cause and preserves last enablement.
    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), false, 4_000)
        .await
        .expect("manual disable");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::Manual),
        "case=operator-disable-cause"
    );
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        1_000,
        "case=disable-preserves-last-enablement"
    );

    // Enable clears the cause and records the new enablement instant.
    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), true, 5_000)
        .await
        .expect("enable");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(keys[0].enabled(), "case=enabled");
    assert_eq!(keys[0].disable_cause(), None, "case=enable-clears-cause");
    assert_eq!(keys[0].last_enabled_at_unix(), 5_000, "case=enable-instant");

    // Invalid-credential latch sets disabled with its cause, preserving the
    // last enablement instant.
    storage
        .latch_invalid_credential(&KeyId::new("alpha"), 5_500)
        .await
        .expect("latch");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(!keys[0].enabled(), "case=latched-disabled");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=latch-cause"
    );
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        5_000,
        "case=latch-preserves-last-enablement"
    );

    // Repeating the latch is idempotent.
    storage
        .latch_invalid_credential(&KeyId::new("alpha"), 5_600)
        .await
        .expect("relatch");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=relatch-idempotent"
    );

    // Operator manual disable overrides an invalid-credential cause and a
    // later observation does not flip it back.
    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), false, 6_000)
        .await
        .expect("manual disable after latch");
    storage
        .latch_invalid_credential(&KeyId::new("alpha"), 7_000)
        .await
        .expect("latch on manual-disabled key is a no-op");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::Manual),
        "case=manual-overrides-invalid-cause"
    );
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        5_000,
        "case=manual-disable-preserves-last-enablement"
    );

    let error = storage
        .latch_invalid_credential(&KeyId::new("ghost"), 100)
        .await
        .expect_err("missing key");
    assert_eq!(error, StorageError::NotFound, "case=unknown-latch");
}

#[tokio::test]
async fn stale_latch_and_manual_disabled_latch_are_noops() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");

    // Observations at or before the last enablement instant are stale.
    for observed_at in [999, 1_000] {
        storage
            .latch_invalid_credential(&KeyId::new("alpha"), observed_at)
            .await
            .expect("stale latch noop");
        let keys = storage.list_upstream_keys().await.expect("list");
        assert!(keys[0].enabled(), "case=stale-stays-enabled-{observed_at}");
        assert_eq!(keys[0].disable_cause(), None, "case=stale-no-cause");
    }
    storage
        .latch_invalid_credential(&KeyId::new("alpha"), 1_001)
        .await
        .expect("newer latch");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(!keys[0].enabled(), "case=newer-latches");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=newer-cause"
    );
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        1_000,
        "case=last-enabled-kept"
    );
}

#[tokio::test]
async fn latch_with_stale_observation_after_reenable_does_not_latch() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");
    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), true, 5_000)
        .await
        .expect("reenable");
    for observed_at in [4_999, 5_000] {
        storage
            .latch_invalid_credential(&KeyId::new("alpha"), observed_at)
            .await
            .expect("stale latch after reenable");
        let keys = storage.list_upstream_keys().await.expect("list");
        assert!(keys[0].enabled(), "case=reenabled-{observed_at}");
        assert_eq!(keys[0].disable_cause(), None, "case=no-cause-{observed_at}");
        assert_eq!(
            keys[0].last_enabled_at_unix(),
            5_000,
            "case=reenable-instant-kept"
        );
    }
    storage
        .latch_invalid_credential(&KeyId::new("alpha"), 5_001)
        .await
        .expect("newer latch");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(!keys[0].enabled(), "case=newer-latches");
    assert_eq!(keys[0].last_enabled_at_unix(), 5_000);
}

#[tokio::test]
async fn batch_upsert_applies_all_records_atomically() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("seed");
    let replacement = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("secret-alpha-new".to_owned()),
        false,
        2_000,
    )
    .with_disable_cause(Some(DisableReason::Manual));
    let batch = [replacement, key_with("beta", "secret-beta", true)];
    storage
        .upsert_upstream_keys(&batch)
        .await
        .expect("batch upsert");
    let keys = storage.list_upstream_keys().await.expect("list");
    let ids: Vec<&str> = keys.iter().map(|k| k.id().as_str()).collect();
    assert_eq!(ids, vec!["alpha", "beta"], "case=batch-ids");
    assert_eq!(keys[0].secret().expose(), "secret-alpha-new");
    assert!(!keys[0].enabled());
    assert_eq!(keys[0].disable_cause(), Some(DisableReason::Manual));
    assert_eq!(keys[1].secret().expose(), "secret-beta");
    assert!(keys[1].enabled());
}

#[tokio::test]
async fn batch_upsert_conflicts_mutate_nothing() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("seed");
    let duplicate_in_batch = [
        key_with("beta", "shared-secret", true),
        key_with("gamma", "shared-secret", true),
    ];
    let error = storage
        .upsert_upstream_keys(&duplicate_in_batch)
        .await
        .expect_err("duplicate within batch");
    assert_eq!(error, StorageError::Conflict, "case=duplicate-batch");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(keys.len(), 1, "case=duplicate-batch-no-mutation");

    let existing_collision = [
        key_with("beta", "secret-beta", true),
        key_with("gamma", "secret-alpha", true),
    ];
    let error = storage
        .upsert_upstream_keys(&existing_collision)
        .await
        .expect_err("collision with existing id");
    assert_eq!(error, StorageError::Conflict, "case=existing-collision");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(keys.len(), 1, "case=existing-collision-no-mutation");
    assert_eq!(keys[0].id().as_str(), "alpha");
}

#[tokio::test]
async fn batch_upsert_reorder_swap_conflicts_atomically() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_keys(&[
            key_with("boot-key-1", "secret-a", true),
            key_with("boot-key-2", "secret-b", true),
        ])
        .await
        .expect("seed pair");
    let swap = [
        key_with("boot-key-1", "secret-b", true),
        key_with("boot-key-2", "secret-a", true),
    ];
    let error = storage
        .upsert_upstream_keys(&swap)
        .await
        .expect_err("reorder swap");
    assert_eq!(error, StorageError::Conflict, "case=swap-conflict");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(
        keys[0].secret().expose(),
        "secret-a",
        "case=swap-unchanged-1"
    );
    assert_eq!(
        keys[1].secret().expose(),
        "secret-b",
        "case=swap-unchanged-2"
    );
}

#[tokio::test]
async fn upsert_carries_disable_cause() {
    let storage = util::storage().await;
    let latched = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("secret-alpha".to_owned()),
        false,
        1_000,
    )
    .with_disable_cause(Some(DisableReason::InvalidCredential));
    storage.upsert_upstream_key(&latched).await.expect("upsert");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=upsert-cause"
    );
}

#[tokio::test]
async fn set_upstream_key_free_models_enabled_toggles_state() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(keys[0].free_models_enabled(), "case=default-true");

    storage
        .set_upstream_key_free_models_enabled(&KeyId::new("alpha"), false)
        .await
        .expect("disable free models");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(!keys[0].free_models_enabled(), "case=disabled");

    storage
        .set_upstream_key_free_models_enabled(&KeyId::new("alpha"), true)
        .await
        .expect("enable free models");
    let keys = storage.list_upstream_keys().await.expect("list");
    assert!(keys[0].free_models_enabled(), "case=re-enabled");

    let missing = storage
        .set_upstream_key_free_models_enabled(&KeyId::new("ghost"), false)
        .await;
    assert!(
        matches!(missing, Err(StorageError::NotFound)),
        "case=missing-key"
    );
}

#[tokio::test]
async fn delete_upstream_key_removes_existing_and_returns_not_found_when_missing() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert alpha");
    storage
        .upsert_upstream_key(&key("beta", true))
        .await
        .expect("upsert beta");

    storage
        .delete_upstream_key(&KeyId::new("alpha"))
        .await
        .expect("delete alpha");

    let keys = storage.list_upstream_keys().await.expect("list");
    let ids: Vec<&str> = keys.iter().map(|k| k.id().as_str()).collect();
    assert_eq!(ids, vec!["beta"], "case=deleted-alpha-only");

    let missing = storage.delete_upstream_key(&KeyId::new("alpha")).await;
    assert!(
        matches!(missing, Err(StorageError::NotFound)),
        "case=delete-missing"
    );
}

#[tokio::test]
async fn set_upstream_key_trace_enabled_toggles_and_preserves() {
    let storage = util::storage().await;
    storage
        .upsert_upstream_key(&key("alpha", true))
        .await
        .expect("upsert");
    assert!(!storage.list_upstream_keys().await.unwrap()[0].trace_enabled());

    storage
        .set_upstream_key_trace_enabled(&KeyId::new("alpha"), true)
        .await
        .expect("enable trace");
    assert!(storage.list_upstream_keys().await.unwrap()[0].trace_enabled());

    storage
        .set_upstream_key_enabled(&KeyId::new("alpha"), false, 2_000)
        .await
        .expect("disable");
    storage
        .set_upstream_key_free_models_enabled(&KeyId::new("alpha"), false)
        .await
        .expect("disable free");
    assert!(storage.list_upstream_keys().await.unwrap()[0].trace_enabled());

    let err = storage
        .set_upstream_key_trace_enabled(&KeyId::new("ghost"), true)
        .await;
    assert_eq!(err, Err(StorageError::NotFound));
}
