//! KeyPoolStore contract tests: upstream key records and enablement.

mod util;

use ocp_kernel_keypool::{DisableReason, KeyId};
use ocp_storage_contract::{KeyPoolStore, StorageError, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;
use util::block_on;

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

#[test]
fn list_upstream_keys_is_empty_initially() {
    let storage = InMemoryStorage::new();
    assert!(
        block_on(storage.list_upstream_keys())
            .expect("list")
            .is_empty()
    );
}

#[test]
fn upserted_keys_list_in_deterministic_id_order() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("zulu", true))).expect("upsert");
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");
    block_on(storage.upsert_upstream_key(&key("mike", false))).expect("upsert");

    let keys = block_on(storage.list_upstream_keys()).expect("list");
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

#[test]
fn upsert_replaces_existing_key_record() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");
    let replacement = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("rotated-secret".to_owned()),
        false,
        2_000,
    );
    block_on(storage.upsert_upstream_key(&replacement)).expect("replace");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].secret().expose(), "rotated-secret");
    assert!(!keys[0].enabled());
}

#[test]
fn set_upstream_key_enabled_toggles_state() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), false, 4_000))
        .expect("disable");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert!(!keys[0].enabled());
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), true, 5_000)).expect("enable");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert!(keys[0].enabled());
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        5_000,
        "case=last-enablement-recorded"
    );
    // Disabling does not erase the re-enable epoch recovery compares against.
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), false, 6_000))
        .expect("disable again");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert_eq!(
        keys[0].last_enabled_at_unix(),
        5_000,
        "case=disable-preserves-last-enablement"
    );
}

#[test]
fn duplicate_secret_under_a_different_id_conflicts_atomically() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");
    let duplicate = StoredUpstreamKey::new(
        KeyId::new("beta"),
        UpstreamKeySecret::new("secret-alpha".to_owned()),
        true,
        2_000,
    );
    let error = block_on(storage.upsert_upstream_key(&duplicate))
        .expect_err("same secret under a new id must conflict");
    assert_eq!(error, StorageError::Conflict, "case=conflict");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert_eq!(keys.len(), 1, "case=rejected write stores nothing");

    // Re-upserting the same id with the same secret stays idempotent.
    let same = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("secret-alpha".to_owned()),
        false,
        3_000,
    );
    block_on(storage.upsert_upstream_key(&same)).expect("same id re-upsert");
}

#[test]
fn set_enabled_on_unknown_key_is_not_found() {
    let storage = InMemoryStorage::new();
    let error = block_on(storage.set_upstream_key_enabled(&KeyId::new("ghost"), true, 5_000))
        .expect_err("missing key");
    assert_eq!(error, StorageError::NotFound);
}

#[test]
fn disable_cause_tracks_operator_state_and_invalid_latch() {
    use ocp_storage_contract::KeyPoolStore;

    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");

    // Operator disable records the manual cause and preserves last enablement.
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), false, 4_000))
        .expect("manual disable");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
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
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), true, 5_000)).expect("enable");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert!(keys[0].enabled(), "case=enabled");
    assert_eq!(keys[0].disable_cause(), None, "case=enable-clears-cause");
    assert_eq!(keys[0].last_enabled_at_unix(), 5_000, "case=enable-instant");

    // Invalid-credential latch sets disabled with its cause, preserving the
    // last enablement instant.
    block_on(storage.latch_invalid_credential(&KeyId::new("alpha"), 5_500)).expect("latch");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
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
    block_on(storage.latch_invalid_credential(&KeyId::new("alpha"), 5_600)).expect("relatch");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=relatch-idempotent"
    );

    // Operator manual disable overrides an invalid-credential cause and a
    // later observation does not flip it back.
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), false, 6_000))
        .expect("manual disable after latch");
    block_on(storage.latch_invalid_credential(&KeyId::new("alpha"), 7_000))
        .expect("latch on manual-disabled key is a no-op");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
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

    let error = block_on(storage.latch_invalid_credential(&KeyId::new("ghost"), 100))
        .expect_err("missing key");
    assert_eq!(error, StorageError::NotFound, "case=unknown-latch");
}

#[test]
fn stale_latch_and_manual_disabled_latch_are_noops() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");

    // Observations at or before the last enablement instant are stale.
    for observed_at in [999, 1_000] {
        block_on(storage.latch_invalid_credential(&KeyId::new("alpha"), observed_at))
            .expect("stale latch noop");
        let keys = block_on(storage.list_upstream_keys()).expect("list");
        assert!(keys[0].enabled(), "case=stale-stays-enabled-{observed_at}");
        assert_eq!(keys[0].disable_cause(), None, "case=stale-no-cause");
    }
    block_on(storage.latch_invalid_credential(&KeyId::new("alpha"), 1_001)).expect("newer latch");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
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

#[test]
fn latch_with_stale_observation_after_reenable_does_not_latch() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), true, 5_000))
        .expect("reenable");
    for observed_at in [4_999, 5_000] {
        block_on(storage.latch_invalid_credential(&KeyId::new("alpha"), observed_at))
            .expect("stale latch after reenable");
        let keys = block_on(storage.list_upstream_keys()).expect("list");
        assert!(keys[0].enabled(), "case=reenabled-{observed_at}");
        assert_eq!(keys[0].disable_cause(), None, "case=no-cause-{observed_at}");
        assert_eq!(
            keys[0].last_enabled_at_unix(),
            5_000,
            "case=reenable-instant-kept"
        );
    }
    block_on(storage.latch_invalid_credential(&KeyId::new("alpha"), 5_001)).expect("newer latch");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert!(!keys[0].enabled(), "case=newer-latches");
    assert_eq!(keys[0].last_enabled_at_unix(), 5_000);
}

#[test]
fn batch_upsert_applies_all_records_atomically() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("seed");
    let replacement = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("secret-alpha-new".to_owned()),
        false,
        2_000,
    )
    .with_disable_cause(Some(DisableReason::Manual));
    let batch = [replacement, key_with("beta", "secret-beta", true)];
    block_on(storage.upsert_upstream_keys(&batch)).expect("batch upsert");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    let ids: Vec<&str> = keys.iter().map(|k| k.id().as_str()).collect();
    assert_eq!(ids, vec!["alpha", "beta"], "case=batch-ids");
    assert_eq!(keys[0].secret().expose(), "secret-alpha-new");
    assert!(!keys[0].enabled());
    assert_eq!(keys[0].disable_cause(), Some(DisableReason::Manual));
    assert_eq!(keys[1].secret().expose(), "secret-beta");
    assert!(keys[1].enabled());
}

#[test]
fn batch_upsert_conflicts_mutate_nothing() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("seed");
    let duplicate_in_batch = [
        key_with("beta", "shared-secret", true),
        key_with("gamma", "shared-secret", true),
    ];
    let error = block_on(storage.upsert_upstream_keys(&duplicate_in_batch))
        .expect_err("duplicate within batch");
    assert_eq!(error, StorageError::Conflict, "case=duplicate-batch");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert_eq!(keys.len(), 1, "case=duplicate-batch-no-mutation");

    let existing_collision = [
        key_with("beta", "secret-beta", true),
        key_with("gamma", "secret-alpha", true),
    ];
    let error = block_on(storage.upsert_upstream_keys(&existing_collision))
        .expect_err("collision with existing id");
    assert_eq!(error, StorageError::Conflict, "case=existing-collision");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert_eq!(keys.len(), 1, "case=existing-collision-no-mutation");
    assert_eq!(keys[0].id().as_str(), "alpha");
}

#[test]
fn batch_upsert_reorder_swap_conflicts_atomically() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_keys(&[
        key_with("boot-key-1", "secret-a", true),
        key_with("boot-key-2", "secret-b", true),
    ]))
    .expect("seed pair");
    let swap = [
        key_with("boot-key-1", "secret-b", true),
        key_with("boot-key-2", "secret-a", true),
    ];
    let error = block_on(storage.upsert_upstream_keys(&swap)).expect_err("reorder swap");
    assert_eq!(error, StorageError::Conflict, "case=swap-conflict");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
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

#[test]
fn upsert_carries_disable_cause() {
    use ocp_storage_contract::KeyPoolStore;

    let storage = InMemoryStorage::new();
    let latched = StoredUpstreamKey::new(
        KeyId::new("alpha"),
        UpstreamKeySecret::new("secret-alpha".to_owned()),
        false,
        1_000,
    )
    .with_disable_cause(Some(DisableReason::InvalidCredential));
    block_on(storage.upsert_upstream_key(&latched)).expect("upsert");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert_eq!(
        keys[0].disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=upsert-cause"
    );
}

#[test]
fn delete_upstream_key_removes_existing_and_returns_not_found_when_missing() {
    use ocp_storage_contract::KeyPoolStore;

    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert alpha");
    block_on(storage.upsert_upstream_key(&key("beta", true))).expect("upsert beta");

    block_on(storage.delete_upstream_key(&KeyId::new("alpha"))).expect("delete alpha");

    let keys = block_on(storage.list_upstream_keys()).expect("list");
    let ids: Vec<&str> = keys.iter().map(|k| k.id().as_str()).collect();
    assert_eq!(ids, vec!["beta"], "case=deleted-alpha-only");

    let missing = block_on(storage.delete_upstream_key(&KeyId::new("alpha")));
    assert!(
        matches!(missing, Err(StorageError::NotFound)),
        "case=delete-missing"
    );
}

#[test]
fn set_upstream_key_trace_enabled_toggles_and_preserves() {
    let storage = InMemoryStorage::new();
    block_on(storage.upsert_upstream_key(&key("alpha", true))).expect("upsert");
    assert!(!block_on(storage.list_upstream_keys()).unwrap()[0].trace_enabled());

    block_on(storage.set_upstream_key_trace_enabled(&KeyId::new("alpha"), true))
        .expect("enable trace");
    assert!(block_on(storage.list_upstream_keys()).unwrap()[0].trace_enabled());

    // Preserved across enable/disable and free_models_enabled toggles.
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), false, 2_000))
        .expect("disable");
    block_on(storage.set_upstream_key_free_models_enabled(&KeyId::new("alpha"), false))
        .expect("disable free");
    let keys = block_on(storage.list_upstream_keys()).unwrap();
    assert!(keys[0].trace_enabled());

    let err = block_on(storage.set_upstream_key_trace_enabled(&KeyId::new("ghost"), true));
    assert_eq!(err, Err(StorageError::NotFound));
}
