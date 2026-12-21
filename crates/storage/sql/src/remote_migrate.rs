//! Additive migrations for pre-existing remote (PostgreSQL/MySQL) databases.
//!
//! These are single additive-table/column operations: absence is the only
//! pre-upgrade state and `IF NOT EXISTS` keeps boot idempotent. Fresh databases
//! reach `push_schema` through the preflight `Fresh` path instead.

#[cfg(any(feature = "postgresql", feature = "mysql"))]
use ocp_storage_contract::StorageError;
#[cfg(any(feature = "postgresql", feature = "mysql"))]
use toasty::Db;

#[cfg(any(feature = "postgresql", feature = "mysql"))]
use crate::uri::DatabaseDialect;

#[cfg(any(feature = "postgresql", feature = "mysql"))]
pub(crate) async fn ensure_remote_ops_checkpoint_table(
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
    let ddl = match dialect {
        DatabaseDialect::Postgres => {
            "CREATE TABLE IF NOT EXISTS ops_checkpoints (
                key_id TEXT PRIMARY KEY NOT NULL,
                boot_id TEXT NOT NULL,
                payload TEXT NOT NULL
            )"
        }
        DatabaseDialect::Mysql => {
            "CREATE TABLE IF NOT EXISTS ops_checkpoints (
                key_id VARCHAR(191) PRIMARY KEY NOT NULL,
                boot_id TEXT NOT NULL,
                payload TEXT NOT NULL
            )"
        }
        DatabaseDialect::Sqlite => unreachable!("sqlite returned above"),
    };
    toasty::sql::query(ddl)
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

/// Adds the multi-provider columns to a pre-existing remote `upstream_keys`
/// table (`docs/specs/core/08-provider-routing.md`): `provider` backfills the
/// default provider id so pre-upgrade keys keep their original provider attribution, and
/// `config_json` is nullable. Idempotent probes keep the operation additive
/// and re-runnable, matching the migration design of this module.
#[cfg(any(feature = "postgresql", feature = "mysql"))]
pub(crate) async fn ensure_remote_upstream_key_columns(
    db: &mut Db,
    dialect: DatabaseDialect,
) -> Result<(), StorageError> {
    if dialect == DatabaseDialect::Sqlite {
        return Ok(());
    }
    let probe = match dialect {
        DatabaseDialect::Postgres => {
            "SELECT column_name::text FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = 'upstream_keys'"
        }
        DatabaseDialect::Mysql => {
            "SELECT column_name FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = 'upstream_keys'"
        }
        DatabaseDialect::Sqlite => unreachable!(),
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
    if columns.is_empty() {
        // The table itself does not exist yet: fresh databases receive the
        // full schema from `push_schema`.
        return Ok(());
    }
    if !columns.iter().any(|c| c == "provider") {
        toasty::sql::query(
            "ALTER TABLE upstream_keys ADD COLUMN provider varchar(64) NOT NULL DEFAULT 'opencode-go'",
        )
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    }
    if !columns.iter().any(|c| c == "config_json") {
        toasty::sql::query("ALTER TABLE upstream_keys ADD COLUMN config_json text")
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
    }
    Ok(())
}
