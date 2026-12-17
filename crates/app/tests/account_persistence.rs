//! Account-service persistence across restart of the real composition.
//!
//! Boots `build_account` over a temporary SQLite file, mutates through the
//! storage port and machine admin API, shuts the server down, reopens the
//! same file, and proves members, admin-added keys, and disabled state
//! survive the restart.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use ocp_app::{AccountBinConfig, AppError, build_account};
use ocp_kernel_accounts::{Member, Role, UserId};
use ocp_kernel_keypool::{DisableReason, KeyId};
use ocp_storage_contract::{AccountStore, KeyPoolStore};
use ocp_storage_sqlite::SqliteStorage;

const SERVICE_TOKEN_PROXY: &str = "persist-proxy-token-32-characters-min!";
const SERVICE_TOKEN_CONSOLE: &str = "persist-console-token-32-characters-min!";
const ADMIN_KEY: &str = "persist-machine-admin-key";
const BOOT_SECRET: &str = "oc_sk_persistbootkey00001";
const ADDED_SECRET: &str = "oc_sk_persistaddedkey0002";

static TEMP_DB_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDb {
    path: PathBuf,
}

impl TempDb {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let seq = TEMP_DB_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("ocp-{tag}-{}-{nanos}-{seq}.sqlite", std::process::id());
        Self {
            path: std::env::temp_dir().join(name),
        }
    }

    fn path(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        // Best-effort cleanup: a failed removal leaves only a file in the
        // operating system temp directory, never in the repository.
        let _ = std::fs::remove_file(&self.path);
        let sidecar_wal = format!("{}-wal", self.path.display());
        let sidecar_shm = format!("{}-shm", self.path.display());
        let _ = std::fs::remove_file(sidecar_wal);
        let _ = std::fs::remove_file(sidecar_shm);
    }
}

fn config_with_keys(db_path: &str, keys: &[&str]) -> AccountBinConfig {
    let joined = keys.join(",");
    let pairs = [
        ("OCP_ACCOUNT_BIND", "127.0.0.1:0"),
        ("OCP_ACCOUNT_DB_PATH", db_path),
        ("OCP_SERVICE_TOKEN_PROXY", SERVICE_TOKEN_PROXY),
        ("OCP_SERVICE_TOKEN_CONSOLE", SERVICE_TOKEN_CONSOLE),
        ("OCP_ADMIN_KEYS", ADMIN_KEY),
        ("OCP_UPSTREAM_KEYS", joined.as_str()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_owned(), value.to_owned()));
    AccountBinConfig::from_pairs(pairs).expect("valid account config")
}

fn config_for(db_path: &str) -> AccountBinConfig {
    config_with_keys(db_path, &[BOOT_SECRET])
}

async fn stored_keys(db_path: &str) -> Vec<(String, String, bool, Option<DisableReason>)> {
    let storage = SqliteStorage::open(db_path)
        .await
        .expect("inspect storage opens");
    storage
        .list_upstream_keys()
        .await
        .expect("inspect stored keys")
        .into_iter()
        .map(|key| {
            (
                key.id().as_str().to_owned(),
                key.secret().expose().to_owned(),
                key.enabled(),
                key.disable_cause(),
            )
        })
        .collect()
}

async fn spawn(router: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind loopback");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        axum::serve(listener, router).await.expect("test server");
    });
    (format!("http://{addr}"), handle)
}

async fn stop(handle: tokio::task::JoinHandle<()>) {
    handle.abort();
    let join = handle.await;
    assert!(join.is_err(), "case=server-aborted");
}

async fn admin_post(client: &reqwest::Client, url: &str, body: &str) -> reqwest::Response {
    client
        .post(url)
        .header("authorization", format!("Bearer {ADMIN_KEY}"))
        .header("content-type", "application/json")
        .body(body.to_owned())
        .send()
        .await
        .expect("admin request")
}

#[tokio::test]
async fn account_state_persists_across_restart() {
    let db = TempDb::new("account-persist");
    let config = config_for(&db.path());
    let client = reqwest::Client::new();

    let services = build_account(&config).await.expect("first build");
    let member = Member::new(
        UserId::new("persist-user"),
        "clerk-persist".to_owned(),
        "persist@example.com".to_owned(),
        "Persist User".to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    services
        .storage()
        .upsert_member(&member)
        .await
        .expect("member persisted");
    // Boot seeding runs before the server starts.
    let seeded = services
        .storage()
        .list_upstream_keys()
        .await
        .expect("seeded keys");
    assert_eq!(seeded.len(), 1, "case=boot-key-seeded");

    let (url, handle) = spawn(services.router()).await;
    let add_body = format!(r#"{{"key":"{ADDED_SECRET}"}}"#);
    let added = admin_post(&client, &format!("{url}/admin/pool/keys"), &add_body).await;
    assert_eq!(added.status(), 201, "case=admin-add-key");
    let added_json: serde_json::Value = added.json().await.expect("added json");
    let added_id = added_json["id"].as_str().expect("added key id").to_owned();
    let disabled = admin_post(
        &client,
        &format!("{url}/admin/pool/keys/{added_id}/disable"),
        "",
    )
    .await;
    assert_eq!(disabled.status(), 200, "case=admin-disable-key");
    let boot_disabled = admin_post(
        &client,
        &format!("{url}/admin/pool/keys/boot-key-1/disable"),
        "",
    )
    .await;
    assert_eq!(boot_disabled.status(), 200, "case=admin-disable-boot-key");
    stop(handle).await;
    drop(services);

    let reopened = build_account(&config).await.expect("reopen same db");
    let stored = reopened
        .storage()
        .find_member(&UserId::new("persist-user"))
        .await
        .expect("member lookup")
        .expect("persisted member");
    assert_eq!(stored.email(), "persist@example.com", "case=member-email");
    assert!(stored.enabled(), "case=member-enabled");

    let (url, handle) = spawn(reopened.router()).await;
    let listed = client
        .get(format!("{url}/admin/pool/keys"))
        .header("authorization", format!("Bearer {ADMIN_KEY}"))
        .send()
        .await
        .expect("list keys");
    assert_eq!(listed.status(), 200, "case=list-keys");
    let body: serde_json::Value = listed.json().await.expect("list json");
    let keys = body["keys"].as_array().expect("keys array");
    let added_row = keys
        .iter()
        .find(|key| key["id"].as_str() == Some(added_id.as_str()))
        .expect("admin-added key persisted");
    assert_eq!(
        added_row["enabled"],
        serde_json::Value::Bool(false),
        "case=disabled-state-persisted"
    );
    let boot_row = keys
        .iter()
        .find(|key| key["id"].as_str() == Some("boot-key-1"))
        .expect("boot key persisted");
    assert_eq!(
        boot_row["enabled"],
        serde_json::Value::Bool(false),
        "case=boot-disabled-state-survives-reseed"
    );
    stop(handle).await;
    drop(reopened);
}

#[tokio::test]
async fn boot_key_seeding_is_positional_and_never_removes_stored_keys() {
    let db = TempDb::new("boot-key-seed");
    let key_a = "oc_sk_bootseedkeyaaaaa1";
    let key_b = "oc_sk_bootseedkeybbbbb2";

    let first = build_account(&config_with_keys(&db.path(), &[key_a, key_b]))
        .await
        .expect("first build");
    let keys = first.storage().list_upstream_keys().await.expect("keys");
    let ids: Vec<&str> = keys.iter().map(|key| key.id().as_str()).collect();
    assert_eq!(ids, vec!["boot-key-1", "boot-key-2"], "case=positional-ids");
    assert_eq!(keys[0].secret().expose(), key_a, "case=first-secret");
    assert_eq!(keys[1].secret().expose(), key_b, "case=second-secret");
    assert!(
        keys[0].enabled() && keys[1].enabled(),
        "case=seeded-enabled"
    );
    first
        .storage()
        .latch_invalid_credential(&KeyId::new("boot-key-2"), u64::MAX)
        .await
        .expect("latch second boot key");
    drop(first);

    // Removing an entry from configuration leaves its stored key untouched.
    let reduced = build_account(&config_with_keys(&db.path(), &[key_a]))
        .await
        .expect("reduced build");
    let keys = reduced.storage().list_upstream_keys().await.expect("keys");
    assert_eq!(keys.len(), 2, "case=removed-key-stays-stored");
    let second = keys
        .iter()
        .find(|key| key.id().as_str() == "boot-key-2")
        .expect("boot-key-2 remains");
    assert_eq!(second.secret().expose(), key_b, "case=secret-unchanged");
    assert!(!second.enabled(), "case=disabled-state-preserved");
    assert_eq!(
        second.disable_cause(),
        Some(DisableReason::InvalidCredential),
        "case=disable-cause-preserved"
    );
    drop(reduced);

    // Reordering entries tries to move a secret onto an existing reserved id.
    // Unique key material rejects seeding fail-closed with no mutation.
    let error = build_account(&config_with_keys(&db.path(), &[key_b, key_a]))
        .await
        .err()
        .expect("reorder conflicts at seeding");
    assert_eq!(
        error,
        AppError::Adapter("upstream key seeding failed"),
        "case=reorder-fails-closed"
    );
    let unchanged = build_account(&config_with_keys(&db.path(), &[key_a]))
        .await
        .expect("records unchanged after failed seed");
    let keys = unchanged
        .storage()
        .list_upstream_keys()
        .await
        .expect("keys");
    assert_eq!(
        keys[0].secret().expose(),
        key_a,
        "case=boot-key-1-unchanged"
    );
    assert_eq!(
        keys[1].secret().expose(),
        key_b,
        "case=boot-key-2-unchanged"
    );
    assert!(!keys[1].enabled(), "case=disabled-unchanged");
}

#[tokio::test]
async fn boot_key_insertion_and_removal_plan_fails_closed_without_mutation() {
    let db = TempDb::new("boot-insert-remove");
    let key_a = "oc_sk_bootinsertkeyaa01";
    let key_b = "oc_sk_bootinsertkeybb02";
    let key_c = "oc_sk_bootinsertkeycc03";
    let key_d = "oc_sk_bootinsertkeydd04";

    let first = build_account(&config_with_keys(&db.path(), &[key_a, key_b, key_c]))
        .await
        .expect("initial build");
    first
        .storage()
        .set_upstream_key_enabled(&KeyId::new("boot-key-1"), false, 9_000_000_000)
        .await
        .expect("manual disable before snapshot");
    drop(first);
    let before = stored_keys(&db.path()).await;
    assert_eq!(before.len(), 3, "case=three-seeded");

    // [A,B,C] -> [D,A,B]: inserting D shifts A and B onto other reserved ids
    // and would drop C without whole-plan validation.
    let error = build_account(&config_with_keys(&db.path(), &[key_d, key_a, key_b]))
        .await
        .err()
        .expect("insertion and removal conflict at seeding");
    assert_eq!(
        error,
        AppError::Adapter("upstream key seeding failed"),
        "case=insert-remove-fails-closed"
    );
    let after = stored_keys(&db.path()).await;
    assert_eq!(after, before, "case=insert-remove-no-mutation");
}

#[tokio::test]
async fn boot_key_duplicate_config_fails_closed_without_mutation() {
    let db = TempDb::new("boot-duplicate");
    let key_a = "oc_sk_bootdupkeyaaaaaaa01";
    let key_b = "oc_sk_bootdupkeybbbbbbb02";

    let error = build_account(&config_with_keys(&db.path(), &[key_a, key_a]))
        .await
        .err()
        .expect("duplicate config fails on fresh db");
    assert_eq!(
        error,
        AppError::Adapter("upstream key seeding failed"),
        "case=duplicate-fresh-fails"
    );
    assert!(
        stored_keys(&db.path()).await.is_empty(),
        "case=duplicate-fresh-no-mutation"
    );

    let seeded = build_account(&config_with_keys(&db.path(), &[key_a, key_b]))
        .await
        .expect("seed distinct keys");
    drop(seeded);
    let before = stored_keys(&db.path()).await;
    let error = build_account(&config_with_keys(&db.path(), &[key_a, key_a]))
        .await
        .err()
        .expect("duplicate config fails on existing db");
    assert_eq!(
        error,
        AppError::Adapter("upstream key seeding failed"),
        "case=duplicate-existing-fails"
    );
    assert_eq!(
        stored_keys(&db.path()).await,
        before,
        "case=duplicate-existing-no-mutation"
    );
}
