//! File-backed alias persistence: definitions and audit survive reopen.
#![cfg(feature = "sqlite")]

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, StorageError, StoredAlias,
};
use ocp_storage_sql::SqlStorage;

struct TempDb {
    path: PathBuf,
}

impl TempDb {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let mut path = std::env::temp_dir();
        path.push(format!(
            "ocp-alias-sqlite-{}-{label}-{nanos}.db",
            std::process::id()
        ));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        // Best-effort test cleanup; a failed removal leaves only a temp file.
        let _ = std::fs::remove_file(&self.path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = self.path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }
    }
}

async fn open_path(path: &Path) -> Result<SqlStorage, StorageError> {
    SqlStorage::open(&format!("sqlite:{}", path.display())).await
}

fn target(weight: u32) -> AliasTarget {
    AliasTarget::new("provider with space", "modèle/with/slash", weight).expect("target")
}

#[tokio::test]
async fn alias_and_audit_survive_reopen() {
    let temp = TempDb::new("reopen");
    {
        let storage = open_path(temp.path()).await.expect("fresh schema");
        let alias = StoredAlias::new("Fast", vec![target(70)], 1, 2).expect("alias");
        let audit = AliasAuditEntry::new(
            "au-create",
            "Fast",
            "admin-1",
            vec![],
            alias.targets().to_vec(),
            2,
        )
        .expect("audit");
        storage
            .apply_alias_change(AliasChange::Create(alias.clone()), audit)
            .await
            .expect("create");

        let updated = alias.with_targets(vec![target(30)], 3).expect("updated");
        let audit = AliasAuditEntry::new(
            "au-update",
            "Fast",
            "admin-1",
            alias.targets().to_vec(),
            updated.targets().to_vec(),
            3,
        )
        .expect("audit");
        storage
            .apply_alias_change(
                AliasChange::Update {
                    alias: updated,
                    expected_updated_at_unix: 2,
                },
                audit,
            )
            .await
            .expect("update");
    }

    let reopened = open_path(temp.path()).await.expect("reopen");
    // Case-sensitive id survives exactly.
    let alias = reopened
        .find_alias("Fast")
        .await
        .expect("find")
        .expect("Fast exists");
    assert_eq!(alias.targets()[0].weight(), 30, "case=targets persisted");
    assert_eq!(alias.created_at_unix(), 1, "case=created preserved");
    assert_eq!(alias.updated_at_unix(), 3, "case=version persisted");
    assert!(
        reopened.find_alias("fast").await.expect("find").is_none(),
        "case=case-sensitive ids"
    );
    let audit = reopened.list_alias_audit("Fast").await.expect("audit");
    assert_eq!(audit.len(), 2, "case=both audit entries persisted");
    assert_eq!(audit[0].id(), "au-update", "case=newest first");
}
