//! Row locks for read-modify-write transactions.
//!
//! SQLite needs none: its write transactions take the database's reserved
//! lock up front. PostgreSQL and MySQL transactions run at `READ COMMITTED`
//! (see `begin_tx`), where two writers can otherwise read the same row and
//! the later absolute write silently drops the earlier increment.

use ocp_storage_contract::StorageError;
use toasty::stmt::Value;
use toasty_core::driver::SqlPlaceholder;

use crate::error::map_error;

/// Attempts at one idempotent batch transaction, whose only expected
/// `Conflict` is losing a race to insert the same key: a unique violation, or
/// a deadlock on MySQL. The loser rolled back whole, and its next attempt
/// finds the winner's row to lock and merge; the bound only stops a
/// pathological pile-up of new keys.
pub(crate) const MAX_WRITE_ATTEMPTS: u32 = 10;

/// Locks the row of `table` identified by `key` until the transaction ends.
///
/// Returns `false` when there was no row to lock. The caller must then insert
/// without reading again: a row another writer commits in between would be
/// read unlocked, while an insert fails safely as a unique violation. On
/// SQLite this is always `true`, meaning "read it, nothing can interleave".
pub(crate) async fn lock_row(
    tx: &mut dyn toasty::Executor,
    table: &str,
    key: &[(&str, Value)],
) -> Result<bool, StorageError> {
    if !tx.capability().select_for_update {
        return Ok(true);
    }
    let numbered = tx.capability().sql_placeholder == Some(SqlPlaceholder::DollarNumber);
    let predicates: Vec<String> = key
        .iter()
        .enumerate()
        .map(|(index, (column, _))| match numbered {
            true => format!("{column} = ${}", index + 1),
            false => format!("{column} = ?"),
        })
        .collect();
    let mut query = toasty::sql::query(format!(
        "SELECT 1 FROM {table} WHERE {} FOR UPDATE",
        predicates.join(" AND ")
    ));
    for (_, value) in key {
        query = query.bind(value.clone());
    }
    Ok(!query.exec(tx).await.map_err(map_error)?.is_empty())
}
