use std::path::Path;

use tokio::io::AsyncReadExt;

use ocp_storage_contract::StorageError;
use toasty::Db;
use toasty_driver_sqlite::Sqlite;

use crate::{
    SqliteStorage,
    error::map_error,
    models::{
        MemberRow, MembershipRow, PrivatePolicyRow, TeamRow, TokenRow, UpstreamKeyRow, UsageRow,
    },
    schema::{self, SchemaState},
};

async fn build(driver: Sqlite) -> Result<Db, StorageError> {
    toasty::Db::builder()
        .models(toasty::models!(
            MemberRow,
            TokenRow,
            PrivatePolicyRow,
            TeamRow,
            MembershipRow,
            UsageRow,
            UpstreamKeyRow
        ))
        .max_pool_size(1)
        .build(driver)
        .await
        .map_err(map_error)
}

pub(crate) async fn open_memory() -> Result<SqliteStorage, StorageError> {
    let db = build(Sqlite::in_memory()).await?;
    db.push_schema().await.map_err(map_error)?;
    Ok(SqliteStorage { db })
}

pub(crate) async fn open_file(path: &Path) -> Result<SqliteStorage, StorageError> {
    if check_existing_file(path).await? {
        create_private_file(path).await?;
    }
    let mut db = build(Sqlite::open(path)).await?;
    migrate_upstream_keys_free_models(&mut db).await?;
    match schema::preflight(&mut db).await? {
        SchemaState::Ready => Ok(SqliteStorage { db }),
        SchemaState::Fresh => {
            db.push_schema().await.map_err(map_error)?;
            Ok(SqliteStorage { db })
        }
    }
}

async fn migrate_upstream_keys_free_models(db: &mut Db) -> Result<(), StorageError> {
    let rows = toasty::sql::query("PRAGMA table_info(\"upstream_keys\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    let has_column = rows.iter().any(|row| {
        row.as_record()
            .and_then(|record| record.as_slice().get(1))
            .and_then(toasty::stmt::Value::as_str)
            == Some("free_models_enabled")
    });
    if !has_column {
        toasty::sql::query(
            "ALTER TABLE upstream_keys ADD COLUMN free_models_enabled BOOLEAN NOT NULL DEFAULT 1",
        )
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    }
    Ok(())
}

/// Checks the existing path or reports that it was absent.
///
/// Returns `true` when `path` is absent so the caller creates a private file
/// with mode 0600 on Unix. Existing files must already deny group and other
/// permission bits, fail closed otherwise, and keep their permissions.
/// Non-files fail closed.
async fn check_existing_file(path: &Path) -> Result<bool, StorageError> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(StorageError::Unavailable);
            }
            ensure_private_permissions(&metadata)?;
            if metadata.len() == 0 {
                return Ok(false);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(_) => return Err(StorageError::Unavailable),
    }
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let mut header = [0u8; 16];
    file.read_exact(&mut header)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if &header != b"SQLite format 3\0" {
        return Err(StorageError::Unavailable);
    }
    Ok(false)
}

#[cfg(unix)]
fn ensure_private_permissions(metadata: &std::fs::Metadata) -> Result<(), StorageError> {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(StorageError::Unavailable);
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_private_permissions(_metadata: &std::fs::Metadata) -> Result<(), StorageError> {
    Ok(())
}

async fn create_private_file(path: &Path) -> Result<(), StorageError> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    match options.open(path).await {
        Ok(_) => Ok(()),
        // A concurrent creator won the race; its file is opened and checked.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(StorageError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDb {
        path: PathBuf,
    }

    impl TempDb {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            Self {
                path: std::env::temp_dir().join(format!(
                    "ocp-schema-{}-{label}-{nanos}.sqlite",
                    std::process::id()
                )),
            }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            // Best-effort test cleanup; a failed removal only leaves temp files.
            let _ = std::fs::remove_file(&self.path);
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut sidecar = self.path.as_os_str().to_os_string();
                sidecar.push(suffix);
                let _ = std::fs::remove_file(PathBuf::from(sidecar));
            }
        }
    }

    async fn fresh_db(temp: &TempDb) {
        open_file(temp.path()).await.expect("fresh schema");
    }

    async fn raw_exec(temp: &TempDb, sql: &str) {
        #[cfg(unix)]
        if !temp.path().exists() {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(temp.path())
                .expect("private raw test file");
        }
        let mut db = build(Sqlite::open(temp.path())).await.expect("raw open");
        toasty::sql::query(sql)
            .exec(&mut db)
            .await
            .expect("raw schema edit");
    }

    async fn assert_unavailable(temp: &TempDb, case: &str) {
        let result = open_file(temp.path()).await;
        assert!(
            matches!(result, Err(StorageError::Unavailable)),
            "case={case}"
        );
    }

    #[tokio::test]
    async fn rejects_partial_schema_missing_table() {
        let temp = TempDb::new("missing-table");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE members").await;
        assert_unavailable(&temp, "missing-table").await;
    }

    #[tokio::test]
    async fn rejects_schema_missing_unique_constraint() {
        for (label, index) in [
            ("tokens-hash", "index_tokens_by_hash"),
            ("teams-name", "index_teams_by_name"),
            ("upstream-secret", "index_upstream_keys_by_secret"),
        ] {
            let temp = TempDb::new(label);
            fresh_db(&temp).await;
            raw_exec(&temp, &format!("DROP INDEX \"{index}\"")).await;
            assert_unavailable(&temp, label).await;
        }
    }

    #[tokio::test]
    async fn rejects_schema_missing_primary_key() {
        let temp = TempDb::new("missing-pk");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE members").await;
        raw_exec(
            &temp,
            "CREATE TABLE members (id TEXT NOT NULL, clerk_subject TEXT NOT NULL, email TEXT NOT NULL, display_name TEXT NOT NULL, role TEXT NOT NULL, enabled BOOLEAN NOT NULL)",
        )
        .await;
        assert_unavailable(&temp, "missing-pk").await;
    }

    #[tokio::test]
    async fn rejects_foreign_database() {
        let temp = TempDb::new("foreign");
        raw_exec(&temp, "CREATE TABLE foreign_rows (id TEXT PRIMARY KEY)").await;
        assert_unavailable(&temp, "foreign").await;
    }

    #[tokio::test]
    async fn rejects_directory_path() {
        let temp = TempDb::new("dir");
        std::fs::create_dir(temp.path()).expect("create directory");
        assert_unavailable(&temp, "directory").await;
        let _ = std::fs::remove_dir(temp.path());
    }

    #[tokio::test]
    async fn migrates_upstream_keys_missing_free_models_enabled() {
        use ocp_storage_contract::KeyPoolStore;

        let temp = TempDb::new("migrate-free-models");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE upstream_keys").await;
        raw_exec(
            &temp,
            "CREATE TABLE upstream_keys (
                id TEXT PRIMARY KEY NOT NULL,
                secret TEXT NOT NULL,
                enabled BOOLEAN NOT NULL,
                created_at_unix INTEGER NOT NULL,
                last_enabled_at_unix INTEGER NOT NULL,
                disable_cause TEXT
            )",
        )
        .await;
        raw_exec(
            &temp,
            "CREATE UNIQUE INDEX index_upstream_keys_by_secret ON upstream_keys (secret)",
        )
        .await;
        raw_exec(
            &temp,
            "INSERT INTO upstream_keys (id, secret, enabled, created_at_unix, last_enabled_at_unix, disable_cause)
             VALUES ('legacy-1', 'secret-legacy-1', 1, 1000, 1000, NULL)",
        )
        .await;

        let storage = open_file(temp.path())
            .await
            .expect("migrates legacy upstream_keys");
        let keys = storage.list_upstream_keys().await.expect("list");
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].id().as_str(), "legacy-1");
        assert!(
            keys[0].free_models_enabled(),
            "case=legacy-row-defaults-true"
        );

        // Re-opening after migration is idempotent.
        let reopened = open_file(temp.path()).await.expect("idempotent reopen");
        let keys = reopened.list_upstream_keys().await.expect("list reopened");
        assert_eq!(keys.len(), 1);
        assert!(keys[0].free_models_enabled(), "case=reopen-still-true");
    }
}
