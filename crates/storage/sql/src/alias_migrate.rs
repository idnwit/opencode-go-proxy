//! Alias-table migrations and the MySQL case-sensitivity guard.
//!
//! Additive and idempotent like every migration here: existing databases gain
//! the alias tables and indexes without touching stored rows, and MySQL id
//! columns are forced to a binary collation so `Fast` and `fast` stay distinct.

use ocp_storage_contract::StorageError;
use toasty::Db;

use crate::schema::{ColumnSpec, TableSpec, nn};
#[cfg(any(feature = "postgresql", feature = "mysql"))]
use crate::uri::DatabaseDialect;

/// Creates the alias tables on a pre-existing SQLite database.
///
/// Absence of `usage_records` marks a fresh database whose `push_schema`
/// path creates everything, so the migration never preempts it.
#[cfg(feature = "sqlite")]
pub(crate) async fn ensure_alias_tables_sqlite(db: &mut Db) -> Result<(), StorageError> {
    let rows = toasty::sql::query("PRAGMA table_info(\"usage_records\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS model_aliases (
            id TEXT PRIMARY KEY NOT NULL,
            targets_json TEXT NOT NULL,
            created_at_unix INTEGER NOT NULL,
            updated_at_unix INTEGER NOT NULL,
            enabled BOOLEAN NOT NULL DEFAULT 1
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    // Databases that already carry `model_aliases` gain the flag with every
    // stored row enabled, matching the contract default.
    crate::migrate::ensure_bool_column(db, "model_aliases", "enabled", true).await?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS model_alias_audit (
            id TEXT PRIMARY KEY NOT NULL,
            alias_id TEXT NOT NULL,
            admin_id TEXT NOT NULL,
            old_targets_json TEXT NOT NULL,
            new_targets_json TEXT NOT NULL,
            at_unix INTEGER NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_model_alias_audit_by_alias_id ON model_alias_audit (alias_id)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

/// Creates the alias tables and audit index on a pre-existing remote database.
///
/// The migration is additive and idempotent. A fresh database must still reach
/// `push_schema` through the `Fresh` preflight path, so the migration only runs
/// when the original `usage_records` table already exists. MySQL primary keys
/// cannot be unbounded `TEXT`, so id columns use bounded binary-collated
/// `VARCHAR(191)` there.
#[cfg(any(feature = "postgresql", feature = "mysql"))]
pub(crate) async fn ensure_remote_alias_tables(
    db: &mut Db,
    dialect: DatabaseDialect,
) -> Result<(), StorageError> {
    let probe = match dialect {
        DatabaseDialect::Postgres => {
            "SELECT COUNT(*)::bigint FROM information_schema.tables WHERE table_schema = current_schema() AND table_name = 'usage_records'"
        }
        DatabaseDialect::Mysql => {
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = DATABASE() AND table_name = 'usage_records'"
        }
        DatabaseDialect::Sqlite => return Ok(()),
    };
    let rows = toasty::sql::query(probe)
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let existing = rows
        .first()
        .and_then(|row| row.as_record())
        .and_then(|record| record.as_slice().first())
        .is_some_and(|value| match value {
            toasty::stmt::Value::I64(count) => *count > 0,
            toasty::stmt::Value::U64(count) => *count > 0,
            _ => false,
        });
    if !existing {
        return Ok(());
    }
    let (id_type, alias_id_type) = match dialect {
        DatabaseDialect::Mysql => (
            "VARCHAR(191) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin",
            "VARCHAR(191) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin",
        ),
        _ => ("TEXT", "TEXT"),
    };
    toasty::sql::query(format!(
        "CREATE TABLE IF NOT EXISTS model_aliases (
            id {id_type} PRIMARY KEY NOT NULL,
            targets_json TEXT NOT NULL,
            created_at_unix BIGINT NOT NULL,
            updated_at_unix BIGINT NOT NULL,
            enabled BOOLEAN NOT NULL DEFAULT TRUE
        )"
    ))
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(format!(
        "CREATE TABLE IF NOT EXISTS model_alias_audit (
            id {id_type} PRIMARY KEY NOT NULL,
            alias_id {alias_id_type} NOT NULL,
            admin_id {alias_id_type} NOT NULL,
            old_targets_json TEXT NOT NULL,
            new_targets_json TEXT NOT NULL,
            at_unix BIGINT NOT NULL
        )"
    ))
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    ensure_audit_index(db, dialect).await?;
    ensure_alias_enabled_column(db, dialect).await?;
    Ok(())
}

/// Adds `enabled` to a pre-existing remote `model_aliases` table.
///
/// Same additive probe pattern as the other remote column migrations: an
/// absent table means a fresh database whose `push_schema` path creates the
/// full schema, and existing rows backfill enabled.
#[cfg(any(feature = "postgresql", feature = "mysql"))]
async fn ensure_alias_enabled_column(
    db: &mut Db,
    dialect: DatabaseDialect,
) -> Result<(), StorageError> {
    let probe = match dialect {
        DatabaseDialect::Postgres => {
            "SELECT column_name::text FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'model_aliases'"
        }
        DatabaseDialect::Mysql => {
            "SELECT column_name FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = 'model_aliases'"
        }
        DatabaseDialect::Sqlite => return Ok(()),
    };
    let rows = toasty::sql::query(probe)
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let columns: Vec<String> = rows
        .iter()
        .filter_map(|row| row.as_record())
        .filter_map(|record| record.as_slice().first())
        .filter_map(|value| value.as_str().map(str::to_owned))
        .collect();
    if columns.is_empty() || columns.iter().any(|c| c == "enabled") {
        return Ok(());
    }
    toasty::sql::query(
        "ALTER TABLE model_aliases ADD COLUMN enabled BOOLEAN NOT NULL DEFAULT TRUE",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

/// Adds the alias-audit lookup index on a pre-existing remote database.
///
/// PostgreSQL supports `CREATE INDEX IF NOT EXISTS`; MySQL does not, so its
/// path probes `information_schema.statistics` first. The index mirrors the
/// SQLite migration and the model's `#[index]` annotation.
#[cfg(any(feature = "postgresql", feature = "mysql"))]
async fn ensure_audit_index(db: &mut Db, dialect: DatabaseDialect) -> Result<(), StorageError> {
    const INDEX: &str = "index_model_alias_audit_by_alias_id";
    match dialect {
        DatabaseDialect::Postgres => {
            toasty::sql::query(format!(
                "CREATE INDEX IF NOT EXISTS {INDEX} ON model_alias_audit (alias_id)"
            ))
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
        }
        DatabaseDialect::Mysql => {
            let rows = toasty::sql::query(format!(
                "SELECT COUNT(*) FROM information_schema.statistics WHERE table_schema = DATABASE() AND table_name = 'model_alias_audit' AND index_name = '{INDEX}'"
            ))
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
            let exists = rows
                .first()
                .and_then(|row| row.as_record())
                .and_then(|record| record.as_slice().first())
                .is_some_and(|value| match value {
                    toasty::stmt::Value::I64(count) => *count > 0,
                    toasty::stmt::Value::U64(count) => *count > 0,
                    _ => false,
                });
            if !exists {
                toasty::sql::query(format!(
                    "CREATE INDEX {INDEX} ON model_alias_audit (alias_id)"
                ))
                .exec(db)
                .await
                .map_err(|_| StorageError::Unavailable)?;
            }
        }
        DatabaseDialect::Sqlite => {}
    }
    Ok(())
}

/// Forces the MySQL alias id columns to a binary collation.
///
/// MySQL's default `utf8mb4` collation is case-insensitive, which would make
/// `Fast` and `fast` the same primary key and violate the case-sensitive alias
/// namespace. Each column's `information_schema` collation is probed first, so
/// the ALTER runs only when it is not already `utf8mb4_bin`. Other dialects
/// compare text exactly already, so this is a no-op there. No MySQL service
/// runs in the test harness; the SQLite suite proves alias behavior and this
/// DDL compiles under the `mysql` feature.
#[cfg(feature = "mysql")]
pub(crate) async fn ensure_mysql_alias_collation(
    db: &mut Db,
    dialect: DatabaseDialect,
) -> Result<(), StorageError> {
    if dialect != DatabaseDialect::Mysql {
        return Ok(());
    }
    for (table, column, alter) in [
        (
            "model_aliases",
            "id",
            "ALTER TABLE model_aliases MODIFY id VARCHAR(191) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL",
        ),
        (
            "model_alias_audit",
            "alias_id",
            "ALTER TABLE model_alias_audit MODIFY alias_id VARCHAR(191) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL",
        ),
    ] {
        let rows = toasty::sql::query(format!(
            "SELECT collation_name FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = '{table}' AND column_name = '{column}'"
        ))
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
        let current = rows
            .first()
            .and_then(|row| row.as_record())
            .and_then(|record| record.as_slice().first())
            .and_then(toasty::stmt::Value::as_str);
        match current {
            Some("utf8mb4_bin") => continue,
            Some(_) => {}
            // Table or column absent: nothing to alter (fresh databases get
            // the schema from push_schema).
            None => continue,
        }
        toasty::sql::query(alter)
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
    }
    Ok(())
}

/// PostgreSQL builds have no MySQL collation to force.
#[cfg(all(not(feature = "mysql"), feature = "postgresql"))]
pub(crate) async fn ensure_mysql_alias_collation(
    _db: &mut Db,
    _dialect: DatabaseDialect,
) -> Result<(), StorageError> {
    Ok(())
}

/// Alias table specs for the existing-database preflight.
pub(crate) fn alias_table_specs() -> Vec<TableSpec> {
    const ALIAS_COLUMNS: [ColumnSpec; 5] = [
        nn("id"),
        nn("targets_json"),
        nn("created_at_unix"),
        nn("updated_at_unix"),
        nn("enabled"),
    ];
    const ALIAS_AUDIT_COLUMNS: [ColumnSpec; 6] = [
        nn("id"),
        nn("alias_id"),
        nn("admin_id"),
        nn("old_targets_json"),
        nn("new_targets_json"),
        nn("at_unix"),
    ];
    vec![
        TableSpec {
            name: "model_aliases",
            columns: &ALIAS_COLUMNS,
            primary_key: &["id"],
            unique: &[],
        },
        TableSpec {
            name: "model_alias_audit",
            columns: &ALIAS_AUDIT_COLUMNS,
            primary_key: &["id"],
            unique: &[],
        },
    ]
}
