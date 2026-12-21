//! Additive time-series table migration for pre-existing SQLite databases.

#[cfg(feature = "sqlite")]
use ocp_storage_contract::StorageError;
#[cfg(feature = "sqlite")]
use toasty::Db;

#[cfg(feature = "sqlite")]
pub(crate) async fn ensure_timeseries_tables(db: &mut Db) -> Result<(), StorageError> {
    let rows = toasty::sql::query("PRAGMA table_info(\"usage_records\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS ts_series (
            series_id TEXT PRIMARY KEY NOT NULL,
            metric TEXT NOT NULL,
            canonical_key TEXT NOT NULL,
            labels_encoded TEXT NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_ts_series_by_metric ON ts_series (metric)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS ts_samples (
            resolution TEXT NOT NULL,
            bucket_ts INTEGER NOT NULL,
            series_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            count INTEGER NOT NULL,
            counter_value INTEGER NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY (resolution, bucket_ts, series_id)
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_ts_samples_by_series_id ON ts_samples (series_id)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS ts_batches (
            batch_id TEXT PRIMARY KEY NOT NULL,
            ingested_at_unix_s INTEGER NOT NULL,
            point_count INTEGER NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_ts_batches_by_ingested_at_unix_s ON ts_batches (ingested_at_unix_s)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}
