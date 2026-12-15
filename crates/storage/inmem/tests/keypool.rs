//! KeyPoolStore contract tests: upstream key records and enablement.

mod util;

use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StorageError, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;
use util::block_on;

fn key(id: &str, enabled: bool) -> StoredUpstreamKey {
    StoredUpstreamKey::new(
        KeyId::new(id),
        UpstreamKeySecret::new(format!("secret-{id}")),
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
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), false)).expect("disable");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert!(!keys[0].enabled());
    block_on(storage.set_upstream_key_enabled(&KeyId::new("alpha"), true)).expect("enable");
    let keys = block_on(storage.list_upstream_keys()).expect("list");
    assert!(keys[0].enabled());
}

#[test]
fn set_enabled_on_unknown_key_is_not_found() {
    let storage = InMemoryStorage::new();
    let error = block_on(storage.set_upstream_key_enabled(&KeyId::new("ghost"), true))
        .expect_err("missing key");
    assert_eq!(error, StorageError::NotFound);
}
