//! `AliasStore` implementation over the durable SQL adapter.
//!
//! Targets persist as the JSON document `docs/specs/console/08-model-aliases.md`
//! names; every write re-validates the decoded shape through the storage
//! contract constructors, so an invalid definition never persists, and every
//! read fails closed as [`StorageError::Unavailable`] on corrupt stored data.
//! One mutation and its audit entry share one transaction.

use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, StorageError, StoredAlias,
};
use serde_json::{Value, json};
use toasty::{Transaction, sql::statement};

use crate::{
    SqlStorage,
    error::map_error,
    models::{AliasAuditRow, AliasRow},
    storage::begin_tx,
    uri::DatabaseDialect,
};

/// Encodes one target set as the persisted JSON array.
fn encode_targets(targets: &[AliasTarget]) -> String {
    let entries: Vec<Value> = targets
        .iter()
        .map(|target| {
            json!({
                "provider": target.provider(),
                "model": target.model(),
                "weight": target.weight(),
                "native_stop": target.native_stop(),
            })
        })
        .collect();
    Value::Array(entries).to_string()
}

/// Decodes one target set, rejecting malformed or out-of-range entries.
fn decode_targets(raw: &str) -> Result<Vec<AliasTarget>, StorageError> {
    let value: Value = serde_json::from_str(raw).map_err(|_| StorageError::Unavailable)?;
    let entries = value.as_array().ok_or(StorageError::Unavailable)?;
    entries
        .iter()
        .map(|entry| {
            let provider = entry
                .get("provider")
                .and_then(Value::as_str)
                .ok_or(StorageError::Unavailable)?;
            let model = entry
                .get("model")
                .and_then(Value::as_str)
                .ok_or(StorageError::Unavailable)?;
            let weight = entry
                .get("weight")
                .and_then(Value::as_u64)
                .and_then(|weight| u32::try_from(weight).ok())
                .ok_or(StorageError::Unavailable)?;
            // Rows written before the flag existed read as native.
            let native_stop = match entry.get("native_stop") {
                None => true,
                Some(value) => value.as_bool().ok_or(StorageError::Unavailable)?,
            };
            AliasTarget::new(provider, model, weight)
                .map(|target| target.with_native_stop(native_stop))
                .map_err(|_| StorageError::Unavailable)
        })
        .collect()
}

/// Rebuilds one stored alias from its row, failing closed on corrupt data.
fn alias_from_row(row: AliasRow) -> Result<StoredAlias, StorageError> {
    let targets = decode_targets(&row.targets_json)?;
    StoredAlias::new(row.id, targets, row.created_at_unix, row.updated_at_unix)
        .and_then(|alias| alias.with_enabled(row.enabled, row.updated_at_unix))
        .map_err(|_| StorageError::Unavailable)
}

fn audit_from_row(row: AliasAuditRow) -> Result<AliasAuditEntry, StorageError> {
    AliasAuditEntry::new(
        row.id,
        row.alias_id,
        row.admin_id,
        decode_targets(&row.old_targets_json)?,
        decode_targets(&row.new_targets_json)?,
        row.at_unix,
    )
    .map_err(|_| StorageError::Unavailable)
}

async fn read_alias(
    tx: &mut Transaction<'_>,
    id: &str,
) -> Result<Option<StoredAlias>, StorageError> {
    AliasRow::filter_by_id(id)
        .first()
        .exec(&mut *tx)
        .await
        .map_err(map_error)?
        .map(alias_from_row)
        .transpose()
}

/// Positional placeholder for the backend's raw-SQL syntax.
fn placeholder(dialect: DatabaseDialect, index: usize) -> String {
    match dialect {
        DatabaseDialect::Sqlite => format!("?{index}"),
        DatabaseDialect::Postgres => format!("${index}"),
        DatabaseDialect::Mysql => "?".to_owned(),
    }
}

async fn insert_alias(tx: &mut Transaction<'_>, alias: &StoredAlias) -> Result<(), StorageError> {
    AliasRow::create()
        .id(alias.id())
        .targets_json(encode_targets(alias.targets()))
        .created_at_unix(alias.created_at_unix())
        .updated_at_unix(alias.updated_at_unix())
        .enabled(alias.enabled())
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

async fn insert_audit(
    tx: &mut Transaction<'_>,
    entry: &AliasAuditEntry,
) -> Result<(), StorageError> {
    AliasAuditRow::create()
        .id(entry.id())
        .alias_id(entry.alias_id())
        .admin_id(entry.admin_id())
        .old_targets_json(encode_targets(entry.old_targets()))
        .new_targets_json(encode_targets(entry.new_targets()))
        .at_unix(entry.at_unix())
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    Ok(())
}

/// Compare-and-swap update: the expected version is part of the UPDATE
/// predicate, so a concurrent transaction that already advanced the row
/// matches zero rows and conflicts instead of silently overwriting.
async fn cas_update(
    tx: &mut Transaction<'_>,
    dialect: DatabaseDialect,
    alias: &StoredAlias,
    expected_updated_at_unix: u64,
) -> Result<(), StorageError> {
    let (p1, p2, p3, p4, p5) = (
        placeholder(dialect, 1),
        placeholder(dialect, 2),
        placeholder(dialect, 3),
        placeholder(dialect, 4),
        placeholder(dialect, 5),
    );
    let sql = format!(
        "UPDATE model_aliases SET targets_json = {p1}, updated_at_unix = {p2}, enabled = {p3} WHERE id = {p4} AND updated_at_unix = {p5}"
    );
    let affected = statement(sql)
        .bind(encode_targets(alias.targets()))
        .bind(alias.updated_at_unix())
        .bind(alias.enabled())
        .bind(alias.id())
        .bind(expected_updated_at_unix)
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    if affected == 0 {
        return Err(StorageError::Conflict);
    }
    Ok(())
}

/// Compare-and-swap delete with the same version predicate as [`cas_update`].
async fn cas_delete(
    tx: &mut Transaction<'_>,
    dialect: DatabaseDialect,
    id: &str,
    expected_updated_at_unix: u64,
) -> Result<(), StorageError> {
    let (p1, p2) = (placeholder(dialect, 1), placeholder(dialect, 2));
    let sql = format!("DELETE FROM model_aliases WHERE id = {p1} AND updated_at_unix = {p2}");
    let affected = statement(sql)
        .bind(id)
        .bind(expected_updated_at_unix)
        .exec(&mut *tx)
        .await
        .map_err(map_error)?;
    if affected == 0 {
        return Err(StorageError::Conflict);
    }
    Ok(())
}

impl AliasStore for SqlStorage {
    async fn list_aliases(&self) -> Result<Vec<StoredAlias>, StorageError> {
        let mut db = self.db();
        let mut rows = AliasRow::all().exec(&mut db).await.map_err(map_error)?;
        rows.sort_by(|left, right| left.id.cmp(&right.id));
        rows.into_iter().map(alias_from_row).collect()
    }

    async fn find_alias(&self, id: &str) -> Result<Option<StoredAlias>, StorageError> {
        let mut db = self.db();
        AliasRow::filter_by_id(id)
            .first()
            .exec(&mut db)
            .await
            .map_err(map_error)?
            .map(alias_from_row)
            .transpose()
    }

    async fn apply_alias_change(
        &self,
        change: AliasChange,
        audit: AliasAuditEntry,
    ) -> Result<(), StorageError> {
        let mut db = self.db();
        let mut tx = begin_tx(&mut db, self.dialect()).await?;
        let current = read_alias(&mut tx, change.alias_id()).await?;
        match &change {
            AliasChange::Create(alias) => {
                if current.is_some() {
                    return Err(StorageError::Conflict);
                }
                change.check_audit(None, &audit)?;
                insert_alias(&mut tx, alias).await?;
            }
            AliasChange::Update {
                alias,
                expected_updated_at_unix,
            } => {
                let current = current.as_ref().ok_or(StorageError::NotFound)?;
                if current.updated_at_unix() != *expected_updated_at_unix {
                    return Err(StorageError::Conflict);
                }
                change.check_audit(Some(current), &audit)?;
                let alias = StoredAlias::new(
                    alias.id(),
                    alias.targets().to_vec(),
                    current.created_at_unix(),
                    alias.updated_at_unix(),
                )?
                .with_enabled(alias.enabled(), alias.updated_at_unix())?;
                cas_update(&mut tx, self.dialect(), &alias, *expected_updated_at_unix).await?;
            }
            AliasChange::Delete {
                id,
                expected_updated_at_unix,
            } => {
                let current = current.as_ref().ok_or(StorageError::NotFound)?;
                if current.updated_at_unix() != *expected_updated_at_unix {
                    return Err(StorageError::Conflict);
                }
                change.check_audit(Some(current), &audit)?;
                cas_delete(&mut tx, self.dialect(), id, *expected_updated_at_unix).await?;
            }
        }
        insert_audit(&mut tx, &audit).await?;
        tx.commit().await.map_err(map_error)?;
        Ok(())
    }

    async fn list_alias_audit(&self, id: &str) -> Result<Vec<AliasAuditEntry>, StorageError> {
        let mut db = self.db();
        let rows = AliasAuditRow::filter_by_alias_id(id)
            .exec(&mut db)
            .await
            .map_err(map_error)?;
        let mut entries: Vec<AliasAuditEntry> = rows
            .into_iter()
            .map(audit_from_row)
            .collect::<Result<_, _>>()?;
        entries.sort_by(|left, right| {
            right
                .at_unix()
                .cmp(&left.at_unix())
                .then_with(|| right.id().cmp(left.id()))
        });
        Ok(entries)
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use ocp_storage_contract::{AliasAuditEntry, AliasChange, AliasTarget, StoredAlias};

    use super::*;

    fn alias(weight: u32) -> StoredAlias {
        StoredAlias::new(
            "a",
            vec![AliasTarget::new("p", "m", weight).expect("target")],
            10,
            10,
        )
        .expect("alias")
    }

    fn audit(id: &str, old: &[AliasTarget], new: &[AliasTarget], at: u64) -> AliasAuditEntry {
        AliasAuditEntry::new(id, "a", "admin-1", old.to_vec(), new.to_vec(), at).expect("audit")
    }

    async fn corrupt(storage: &SqlStorage, sql: &str) {
        let mut db = storage.db();
        toasty::sql::query(sql)
            .exec(&mut db)
            .await
            .expect("raw corrupting update");
    }

    #[test]
    fn native_stop_round_trips_and_defaults_on_for_older_rows() {
        let off = AliasTarget::new("p", "m", 1)
            .expect("target")
            .with_native_stop(false);
        let decoded = decode_targets(&encode_targets(std::slice::from_ref(&off)));
        assert_eq!(decoded, Ok(vec![off]), "case=round-trip");

        let older = decode_targets(r#"[{"provider":"p","model":"m","weight":1}]"#).expect("older");
        assert!(older[0].native_stop(), "case=absent reads as native");
        assert_eq!(
            decode_targets(r#"[{"provider":"p","model":"m","weight":1,"native_stop":1}]"#),
            Err(StorageError::Unavailable),
            "case=corrupt flag fails closed"
        );
    }

    #[tokio::test]
    async fn change_and_audit_are_atomic_and_cas_guarded() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        let original = alias(1);
        storage
            .apply_alias_change(
                AliasChange::Create(original.clone()),
                audit("au-create", &[], original.targets(), 10),
            )
            .await
            .expect("create");

        // Insert-only create never overwrites.
        assert_eq!(
            storage
                .apply_alias_change(
                    AliasChange::Create(alias(9)),
                    audit("au-dup", &[], alias(9).targets(), 11),
                )
                .await,
            Err(StorageError::Conflict),
            "case=create-conflict"
        );

        // Stale version conflicts and stores no audit.
        let changed = original
            .with_targets(vec![AliasTarget::new("p", "m", 5).expect("target")], 12)
            .expect("changed");
        assert_eq!(
            storage
                .apply_alias_change(
                    AliasChange::Update {
                        alias: changed.clone(),
                        expected_updated_at_unix: 99,
                    },
                    audit("au-stale", original.targets(), changed.targets(), 12),
                )
                .await,
            Err(StorageError::Conflict),
            "case=cas-conflict"
        );
        let current = storage.find_alias("a").await.expect("find").expect("a");
        assert_eq!(current.targets()[0].weight(), 1, "case=unchanged");
        assert_eq!(
            storage.list_alias_audit("a").await.expect("audit").len(),
            1,
            "case=no-orphan-audit"
        );

        // Corrupt stored JSON fails closed on read.
        corrupt(
            &storage,
            "UPDATE model_aliases SET targets_json = 'not json' WHERE id = 'a'",
        )
        .await;
        assert!(
            matches!(
                storage.find_alias("a").await,
                Err(StorageError::Unavailable)
            ),
            "case=corrupt-row-fails-closed"
        );
    }

    struct TempDb {
        path: std::path::PathBuf,
    }

    impl TempDb {
        fn new(label: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let mut path = std::env::temp_dir();
            path.push(format!(
                "ocp-alias-cas-{}-{label}-{nanos}.db",
                std::process::id()
            ));
            Self { path }
        }

        fn path(&self) -> &std::path::Path {
            &self.path
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            // Best-effort test cleanup; a failed removal leaves a temp file.
            let _ = std::fs::remove_file(&self.path);
            for suffix in ["-wal", "-shm", "-journal"] {
                let mut sidecar = self.path.as_os_str().to_os_string();
                sidecar.push(suffix);
                let _ = std::fs::remove_file(std::path::PathBuf::from(sidecar));
            }
        }
    }

    #[tokio::test]
    async fn cas_update_predicate_rejects_stale_version_without_overwriting() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        let original = alias(1);
        storage
            .apply_alias_change(
                AliasChange::Create(original.clone()),
                audit("au-seed", &[], original.targets(), 10),
            )
            .await
            .expect("create");
        let winner = original
            .with_targets(vec![AliasTarget::new("p", "m", 2).expect("target")], 11)
            .expect("winner");
        storage
            .apply_alias_change(
                AliasChange::Update {
                    alias: winner.clone(),
                    expected_updated_at_unix: 10,
                },
                audit("au-win", original.targets(), winner.targets(), 11),
            )
            .await
            .expect("winner commits");

        // Bypass the pre-check: the version lives in the UPDATE predicate, so
        // a stale writer still matches zero rows.
        let stale = original
            .with_targets(vec![AliasTarget::new("p", "m", 3).expect("target")], 12)
            .expect("stale");
        let mut db = storage.db();
        let mut tx = db.transaction().await.expect("tx");
        assert_eq!(
            cas_update(&mut tx, DatabaseDialect::Sqlite, &stale, 10).await,
            Err(StorageError::Conflict),
            "case=predicate-rejects-stale"
        );
        drop(tx);
        let current = storage.find_alias("a").await.expect("find").expect("a");
        assert_eq!(current.targets()[0].weight(), 2, "case=winner-intact");
    }

    #[test]
    fn placeholders_match_backend_binding_syntax() {
        for (dialect, index, want) in [
            (DatabaseDialect::Sqlite, 1, "?1"),
            (DatabaseDialect::Sqlite, 12, "?12"),
            (DatabaseDialect::Postgres, 1, "$1"),
            (DatabaseDialect::Postgres, 12, "$12"),
            (DatabaseDialect::Mysql, 1, "?"),
            (DatabaseDialect::Mysql, 12, "?"),
        ] {
            assert_eq!(
                placeholder(dialect, index),
                want,
                "case={dialect:?}-{index}"
            );
        }
    }

    #[tokio::test]
    async fn cas_delete_predicate_rejects_stale_version_without_deleting() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        let original = alias(1);
        storage
            .apply_alias_change(
                AliasChange::Create(original.clone()),
                audit("au-seed", &[], original.targets(), 10),
            )
            .await
            .expect("create");
        let winner = original
            .with_targets(vec![AliasTarget::new("p", "m", 2).expect("target")], 11)
            .expect("winner");
        storage
            .apply_alias_change(
                AliasChange::Update {
                    alias: winner.clone(),
                    expected_updated_at_unix: 10,
                },
                audit("au-win", original.targets(), winner.targets(), 11),
            )
            .await
            .expect("winner commits");

        // Bypass the pre-check: the version lives in the DELETE predicate, so
        // a stale deleter matches zero rows and leaves the winner intact.
        let mut db = storage.db();
        let mut tx = db.transaction().await.expect("tx");
        assert_eq!(
            cas_delete(&mut tx, DatabaseDialect::Sqlite, "a", 10).await,
            Err(StorageError::Conflict),
            "case=predicate-rejects-stale"
        );
        drop(tx);
        assert!(
            storage.find_alias("a").await.expect("find").is_some(),
            "case=winner-not-deleted"
        );

        let mut tx = db.transaction().await.expect("tx");
        cas_delete(&mut tx, DatabaseDialect::Sqlite, "a", 11)
            .await
            .expect("current version deletes");
        tx.commit().await.expect("commit");
        assert!(
            storage.find_alias("a").await.expect("find").is_none(),
            "case=current-version-deleted"
        );
    }

    #[tokio::test]
    async fn duplicate_audit_id_conflicts_and_rolls_back_the_mutation() {
        let storage = SqlStorage::in_memory().await.expect("schema");
        let original = alias(1);
        storage
            .apply_alias_change(
                AliasChange::Create(original.clone()),
                audit("au-same", &[], original.targets(), 10),
            )
            .await
            .expect("create");
        let changed = original
            .with_targets(vec![AliasTarget::new("p", "m", 5).expect("target")], 11)
            .expect("changed");
        let result = storage
            .apply_alias_change(
                AliasChange::Update {
                    alias: changed.clone(),
                    expected_updated_at_unix: 10,
                },
                audit("au-same", original.targets(), changed.targets(), 11),
            )
            .await;
        assert_eq!(
            result,
            Err(StorageError::Conflict),
            "case=duplicate-audit-id"
        );
        let current = storage.find_alias("a").await.expect("find").expect("a");
        assert_eq!(
            current.targets()[0].weight(),
            1,
            "case=mutation-rolled-back"
        );
        assert_eq!(
            storage.list_alias_audit("a").await.expect("audit").len(),
            1,
            "case=no-second-audit-row"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_updates_yield_one_winner_on_multi_connection_sqlite() {
        let temp = TempDb::new("concurrent");
        let storage = crate::setup::open_sqlite_file_for_concurrency(temp.path(), 4)
            .await
            .expect("file schema");
        let original = alias(1);
        storage
            .apply_alias_change(
                AliasChange::Create(original.clone()),
                audit("au-seed", &[], original.targets(), 10),
            )
            .await
            .expect("create");

        let mut handles = Vec::new();
        for index in 0..4u32 {
            let storage = storage.clone();
            let original = original.clone();
            handles.push(tokio::spawn(async move {
                let updated = original
                    .with_targets(
                        vec![AliasTarget::new("p", "m", index + 2).expect("target")],
                        11,
                    )
                    .expect("updated");
                let audit = AliasAuditEntry::new(
                    format!("au-{index}"),
                    "a",
                    "admin-1",
                    original.targets().to_vec(),
                    updated.targets().to_vec(),
                    11,
                )
                .expect("audit");
                storage
                    .apply_alias_change(
                        AliasChange::Update {
                            alias: updated,
                            expected_updated_at_unix: 10,
                        },
                        audit,
                    )
                    .await
            }));
        }
        let mut winners = 0;
        let mut conflicts = 0;
        for handle in handles {
            match handle.await.expect("task") {
                Ok(()) => winners += 1,
                Err(StorageError::Conflict) => conflicts += 1,
                other => panic!("unexpected outcome {other:?}"),
            }
        }
        assert_eq!(winners, 1, "exactly one version winner");
        assert_eq!(conflicts, 3, "every other editor conflicts");
        assert_eq!(
            storage.list_alias_audit("a").await.expect("audit").len(),
            2,
            "seed plus one winner audited"
        );
    }
}
