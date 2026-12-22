//! Recovery from a `usage_rollups` rebuild interrupted by an older release.
//!
//! Older releases ran the rebuild's `CREATE usage_rollups_new`, `INSERT`,
//! `DROP usage_rollups`, and `RENAME` as separate statements, so a crash
//! could leave the staging table behind, with or without the original.

use ocp_storage_contract::StorageError;

use crate::migrate::{read_rollup_columns, rollup_select_exprs};

async fn rows(
    tx: &mut dyn toasty::Executor,
    sql: impl Into<String>,
) -> Result<Vec<toasty::stmt::Value>, StorageError> {
    toasty::sql::query(sql)
        .exec(tx)
        .await
        .map_err(|_| StorageError::Unavailable)
}

/// Resolves a leftover `usage_rollups_new` before the regular migration runs.
///
/// Every row survives: the original is dropped only when empty, and the
/// staging table only when each of its rows is also in the original. Anything
/// else is ambiguous and fails closed as [`StorageError::Unavailable`] with
/// both tables untouched, for an operator to reconcile by hand.
pub(crate) async fn recover_interrupted_rebuild(
    tx: &mut dyn toasty::Executor,
) -> Result<(), StorageError> {
    let staging = rows(tx, "PRAGMA table_info(\"usage_rollups_new\")").await?;
    if staging.is_empty() {
        return Ok(());
    }
    let original = rows(tx, "PRAGMA table_info(\"usage_rollups\")").await?;
    if original.is_empty() {
        return finish_rename(tx).await;
    }
    let original_has_rows = !rows(tx, "SELECT 1 FROM usage_rollups LIMIT 1")
        .await?
        .is_empty();
    if !original_has_rows {
        rows(tx, "DROP TABLE usage_rollups").await?;
        return finish_rename(tx).await;
    }
    let (staging_cols, _) = read_rollup_columns(&staging)?;
    let (original_cols, _) = read_rollup_columns(&original)?;
    let only_in_staging = format!(
        "SELECT 1 FROM (SELECT {} FROM usage_rollups_new EXCEPT SELECT {} FROM usage_rollups) LIMIT 1",
        rollup_select_exprs(&staging_cols),
        rollup_select_exprs(&original_cols)
    );
    if !rows(tx, only_in_staging).await?.is_empty() {
        return Err(StorageError::Unavailable);
    }
    rows(tx, "DROP TABLE usage_rollups_new").await?;
    Ok(())
}

async fn finish_rename(tx: &mut dyn toasty::Executor) -> Result<(), StorageError> {
    rows(tx, "ALTER TABLE usage_rollups_new RENAME TO usage_rollups").await?;
    Ok(())
}
