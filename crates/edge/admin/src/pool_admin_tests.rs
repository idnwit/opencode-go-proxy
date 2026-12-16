//! Machine-admin pool tests: duplicate rejection parity with the console,
//! propagation-failure surfacing, and meter visibility after a poll.

use std::sync::{Arc, Mutex};

use ocp_edge_api::AdminHandler;
use ocp_kernel_keypool::{
    KeyId, KeyPool, KeyPoolError, KeyStatus, MeterSnapshot, MeterStatus, UnixSeconds,
    UpstreamMeters,
};

use crate::error::AdminError;
use crate::inspect::PoolInspector;
use crate::testsupport::{block_on, service, service_with};
use crate::wire_tests::{get, json_body, post};

const KEY_MATERIAL: &str = "oc_sk_abcdefghijklmnop";

#[test]
fn duplicate_upstream_key_material_conflicts_identically_to_console() {
    let service = service();
    block_on(service.add_upstream_key(KEY_MATERIAL)).expect("first add succeeds");
    let error = block_on(service.add_upstream_key(KEY_MATERIAL))
        .expect_err("second add of the same secret must conflict");
    assert!(
        matches!(error, AdminError::Conflict(_)),
        "case=conflict semantics: {error:?}"
    );
    assert_eq!(error.status(), 409, "case=wire status parity with console");
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert_eq!(keys.len(), 1, "case=exactly one record stored");
}

#[test]
fn duplicate_upstream_key_wire_conflict_is_409() {
    let service = service();
    let body = format!(r#"{{"key":"{KEY_MATERIAL}"}}"#);
    let first =
        block_on(service.handle(post("/admin/pool/keys", body.as_bytes()))).expect("handled");
    assert_eq!(first.status(), 201, "case=first created");
    let second =
        block_on(service.handle(post("/admin/pool/keys", body.as_bytes()))).expect("handled");
    assert_eq!(second.status(), 409, "case=duplicate conflicts");
    let body = json_body(&second);
    assert_eq!(body["error"]["type"], "admin_conflict", "case=stable code");
}

/// An inspector whose mutations always fail, simulating a live pool that
/// diverged from storage (e.g. keys added while the forwarder was down).
struct DivergedInspector;

impl PoolInspector for DivergedInspector {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        Vec::new()
    }
    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Err(KeyPoolError::UnknownKey)
    }
    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Err(KeyPoolError::UnknownKey)
    }
}

#[test]
fn set_enabled_propagation_failure_surfaces_as_error() {
    let service = service_with(Box::new(DivergedInspector));
    let added = block_on(service.add_upstream_key(KEY_MATERIAL));
    assert!(
        matches!(added, Err(AdminError::RuntimePropagation)),
        "case=add propagation failure surfaces: {added:?}"
    );
    // Persistence succeeded before the propagation failure: the record is
    // stored, so the operator-visible error reflects a runtime-only failure.
    let keys = block_on(service.list_upstream_keys()).expect("list");
    assert_eq!(keys.len(), 1, "case=storage write applied before failure");
}

#[test]
fn set_enabled_unknown_key_propagation_surfaces_over_wire() {
    // Storage holds the key but the live pool rejects the mutation: the
    // operator must see a failure, not a silent 200.
    struct StorageOnly;
    impl PoolInspector for StorageOnly {
        fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
            Vec::new()
        }
        fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
            Err(KeyPoolError::UnknownKey)
        }
        fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
            Ok(())
        }
    }
    let service = service_with(Box::new(StorageOnly));
    let added = block_on(service.handle(post(
        "/admin/pool/keys",
        format!(r#"{{"key":"{KEY_MATERIAL}"}}"#).as_bytes(),
    )))
    .expect("handled");
    assert_eq!(added.status(), 201, "case=add propagates fine");
    let id = json_body(&added)["id"].as_str().expect("id").to_owned();

    let disable = block_on(service.handle(post(&format!("/admin/pool/keys/{id}/disable"), b"")))
        .expect("handled");
    assert_eq!(
        disable.status(),
        500,
        "case=propagation failure surfaces as server error"
    );
    let body = json_body(&disable);
    assert_eq!(
        body["error"]["type"], "admin_runtime_propagation_failed",
        "case=stable propagation code"
    );
}

/// Inspector backed by the real kernel pool: meters pushed the way the
/// forwarder pushes them after a console poll.
struct KernelPoolInspector {
    pool: Arc<Mutex<KeyPool>>,
}

impl PoolInspector for KernelPoolInspector {
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus> {
        self.pool.lock().expect("test lock").statuses(now)
    }
    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        self.pool
            .lock()
            .expect("test lock")
            .set_enabled(key, enabled)
    }
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError> {
        self.pool.lock().expect("test lock").add_key(key.clone())
    }
}

/// After a successful meter poll lands in the runtime pool, the machine
/// admin `/admin/pool` JSON view carries those meters.
#[test]
fn pool_json_shows_meters_after_they_land_in_the_runtime_pool() {
    let kernel = Arc::new(Mutex::new(KeyPool::new(vec![KeyId::new("ocuk_one")])));
    let service = service_with(Box::new(KernelPoolInspector {
        pool: Arc::clone(&kernel),
    }));

    // Before any poll: meters are null in the JSON view.
    let response = block_on(service.handle(get("/admin/pool"))).expect("handled");
    let body = json_body(&response);
    assert_eq!(
        body["keys"][0]["meters"]["monthly"],
        serde_json::Value::Null,
        "case=absent before poll"
    );

    // The post-poll push: same kernel call the forwarder performs.
    let observed = crate::testsupport::FIXED_NOW_SECS;
    let meters = UpstreamMeters::new(
        Some(MeterSnapshot::new(
            MeterStatus::Ok,
            30,
            observed + 7_200,
            observed,
        )),
        None,
        Some(MeterSnapshot::new(
            MeterStatus::RateLimited,
            100,
            observed + 86_400,
            observed,
        )),
    );
    kernel
        .lock()
        .expect("test lock")
        .update_meters(&KeyId::new("ocuk_one"), meters)
        .expect("key known");

    let response = block_on(service.handle(get("/admin/pool"))).expect("handled");
    let body = json_body(&response);
    let key = &body["keys"][0];
    assert_eq!(
        key["meters"]["rolling"]["percent"], 30,
        "case=rolling visible"
    );
    assert_eq!(
        key["meters"]["monthly"]["status"], "rate-limited",
        "case=rate-limited monthly visible after poll"
    );
}
