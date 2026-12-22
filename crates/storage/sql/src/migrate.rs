//! Additive schema migrations for pre-existing databases.
//!
//! `push_schema` creates the full schema on fresh databases; everything
//! here reconciles databases written by older versions. Migrations are
//! additive and idempotent: they run at every boot before preflight and
//! converge the schema instead of versioning it. The sqlite path owns the
//! general column/table machinery; remote dialects currently migrate only
//! single additive tables whose absence marks the pre-upgrade state.

#[cfg(feature = "sqlite")]
use ocp_storage_contract::StorageError;
#[cfg(feature = "sqlite")]
use toasty::Db;

#[cfg(feature = "sqlite")]
use crate::{storage::begin_tx, uri::DatabaseDialect};

#[cfg(feature = "sqlite")]
pub(crate) async fn migrate_existing_schema(db: &mut Db) -> Result<(), StorageError> {
    ensure_bool_column(db, "upstream_keys", "free_models_enabled", true).await?;
    ensure_bool_column(db, "upstream_keys", "trace_enabled", false).await?;
    ensure_text_column(
        db,
        "upstream_keys",
        "provider",
        "varchar(64)",
        Some("opencode-go"),
    )
    .await?;
    ensure_text_column(db, "upstream_keys", "config_json", "text", None).await?;
    ensure_bool_column(db, "members", "trace_enabled", false).await?;
    ensure_bool_column(db, "tokens", "trace_enabled", false).await?;
    ensure_rollup_tables(db).await?;
    crate::timeseries_migrate::ensure_timeseries_tables(db).await?;
    ensure_ops_checkpoint_table_sqlite(db).await?;
    crate::alias_migrate::ensure_alias_tables_sqlite(db).await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
pub(crate) async fn ensure_bool_column(
    db: &mut Db,
    table: &str,
    column: &str,
    default_value: bool,
) -> Result<(), StorageError> {
    let rows = toasty::sql::query(format!("PRAGMA table_info(\"{table}\")"))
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
            == Some(column)
    });
    if !has_column {
        let default_int = if default_value { 1 } else { 0 };
        toasty::sql::query(format!(
            "ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" BOOLEAN NOT NULL DEFAULT {default_int}"
        ))
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn ensure_rollup_tables(db: &mut Db) -> Result<(), StorageError> {
    let rows = toasty::sql::query("PRAGMA table_info(\"usage_records\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    // One transaction: a crash or failure anywhere leaves the previous tables.
    let mut tx = begin_tx(db, DatabaseDialect::Sqlite).await?;
    crate::rollup_recovery::recover_interrupted_rebuild(&mut tx).await?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS usage_rollups (
            utc_day TEXT NOT NULL,
            user_id TEXT NOT NULL,
            downstream_key_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            model TEXT NOT NULL,
            protocol TEXT NOT NULL,
            requests INTEGER NOT NULL,
            incomplete_requests INTEGER NOT NULL,
            failed_requests INTEGER NOT NULL,
            input_tokens INTEGER NOT NULL,
            output_tokens INTEGER NOT NULL,
            reasoning_tokens INTEGER NOT NULL,
            cache_read_tokens INTEGER NOT NULL,
            cache_write_tokens INTEGER NOT NULL,
            cost_micro_usd INTEGER NOT NULL,
            allowance INTEGER NOT NULL,
            first_byte_ms_sum INTEGER NOT NULL,
            first_byte_count INTEGER NOT NULL,
            total_ms_sum INTEGER NOT NULL,
            gen_ms_sum INTEGER NOT NULL,
            gen_output_tokens INTEGER NOT NULL,
            cost_known_requests INTEGER NOT NULL,
            PRIMARY KEY (utc_day, user_id, downstream_key_id, provider, model, protocol)
        )",
    )
    .exec(&mut tx)
    .await
    .map_err(|_| StorageError::Unavailable)?;

    migrate_usage_rollups_columns(&mut tx).await?;

    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_usage_rollups_by_user_id ON usage_rollups (user_id)",
    )
    .exec(&mut tx)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS usage_rollup_batches (
            batch_id TEXT PRIMARY KEY NOT NULL,
            delta_count INTEGER NOT NULL
        )",
    )
    .exec(&mut tx)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    tx.commit().await.map_err(|_| StorageError::Unavailable)
}

/// Adds one missing text-flavored column to a pre-existing table.
///
/// `provider` is not nullable and backfills the default provider id so
/// pre-upgrade keys keep their original provider attribution; `config_json` is nullable and
/// needs no default. No-op when the table itself does not exist yet — fresh
/// databases receive the full schema from `push_schema`.
#[cfg(feature = "sqlite")]
async fn ensure_text_column(
    db: &mut Db,
    table: &str,
    column: &str,
    column_type: &str,
    backfill: Option<&str>,
) -> Result<(), StorageError> {
    let rows = toasty::sql::query(format!("PRAGMA table_info(\"{table}\")"))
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
            == Some(column)
    });
    if has_column {
        return Ok(());
    }
    let constraint = match backfill {
        Some(value) => format!(" NOT NULL DEFAULT '{value}'"),
        None => String::new(),
    };
    toasty::sql::query(format!(
        "ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" {column_type}{constraint}"
    ))
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

#[cfg(feature = "sqlite")]
const INT_METRIC_COLS: [&str; 16] = [
    "requests",
    "incomplete_requests",
    "failed_requests",
    "input_tokens",
    "output_tokens",
    "reasoning_tokens",
    "cache_read_tokens",
    "cache_write_tokens",
    "cost_micro_usd",
    "allowance",
    "first_byte_ms_sum",
    "first_byte_count",
    "total_ms_sum",
    "gen_ms_sum",
    "gen_output_tokens",
    "cost_known_requests",
];

/// Reads column names and whether `provider` sits in the primary key from `PRAGMA table_info` rows.
#[cfg(feature = "sqlite")]
pub(crate) fn read_rollup_columns(
    info_rows: &[toasty::stmt::Value],
) -> Result<(Vec<String>, bool), StorageError> {
    let mut existing_cols = Vec::with_capacity(info_rows.len());
    let mut provider_in_pk = false;
    for row in info_rows {
        let fields = row
            .as_record()
            .map(|record| record.as_slice())
            .ok_or(StorageError::Unavailable)?;
        let Some(name) = fields.get(1).and_then(toasty::stmt::Value::as_str) else {
            return Err(StorageError::Unavailable);
        };
        let pk_order = match fields.get(5) {
            Some(toasty::stmt::Value::I64(v)) => *v,
            _ => return Err(StorageError::Unavailable),
        };
        if name == "provider" && pk_order > 0 {
            provider_in_pk = true;
        }
        existing_cols.push(name.to_owned());
    }
    Ok((existing_cols, provider_in_pk))
}

/// Builds the SELECT expression list copying old column data into the rebuilt table.
#[cfg(feature = "sqlite")]
pub(crate) fn rollup_select_exprs(existing_cols: &[String]) -> String {
    let has_col = |col: &str| existing_cols.iter().any(|c| c == col);
    let provider_expr = if has_col("provider") {
        "provider"
    } else {
        "'opencode-go'"
    };
    let mut select_exprs = vec![
        "utc_day".to_owned(),
        "user_id".to_owned(),
        "downstream_key_id".to_owned(),
        provider_expr.to_owned(),
        "model".to_owned(),
        "protocol".to_owned(),
    ];
    for col in INT_METRIC_COLS {
        if has_col(col) {
            select_exprs.push(col.to_owned());
        } else {
            select_exprs.push("0".to_owned());
        }
    }
    select_exprs.join(", ")
}

/// Rebuilds `usage_rollups` so `provider` joins the primary key, copying rows forward.
///
/// The caller's transaction makes the four statements one atomic step.
#[cfg(feature = "sqlite")]
async fn rebuild_rollups_with_provider_pk(
    tx: &mut dyn toasty::Executor,
    existing_cols: &[String],
) -> Result<(), StorageError> {
    toasty::sql::query(
        "CREATE TABLE usage_rollups_new (
            utc_day TEXT NOT NULL,
            user_id TEXT NOT NULL,
            downstream_key_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            model TEXT NOT NULL,
            protocol TEXT NOT NULL,
            requests INTEGER NOT NULL,
            incomplete_requests INTEGER NOT NULL,
            failed_requests INTEGER NOT NULL,
            input_tokens INTEGER NOT NULL,
            output_tokens INTEGER NOT NULL,
            reasoning_tokens INTEGER NOT NULL,
            cache_read_tokens INTEGER NOT NULL,
            cache_write_tokens INTEGER NOT NULL,
            cost_micro_usd INTEGER NOT NULL,
            allowance INTEGER NOT NULL,
            first_byte_ms_sum INTEGER NOT NULL,
            first_byte_count INTEGER NOT NULL,
            total_ms_sum INTEGER NOT NULL,
            gen_ms_sum INTEGER NOT NULL,
            gen_output_tokens INTEGER NOT NULL,
            cost_known_requests INTEGER NOT NULL,
            PRIMARY KEY (utc_day, user_id, downstream_key_id, provider, model, protocol)
        )",
    )
    .exec(&mut *tx)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    let insert_sql = format!(
        "INSERT INTO usage_rollups_new (
            utc_day, user_id, downstream_key_id, provider, model, protocol,
            requests, incomplete_requests, failed_requests, input_tokens, output_tokens,
            reasoning_tokens, cache_read_tokens, cache_write_tokens, cost_micro_usd,
            allowance, first_byte_ms_sum, first_byte_count, total_ms_sum, gen_ms_sum,
            gen_output_tokens, cost_known_requests
        ) SELECT {} FROM usage_rollups",
        rollup_select_exprs(existing_cols)
    );
    toasty::sql::query(insert_sql)
        .exec(&mut *tx)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query("DROP TABLE usage_rollups")
        .exec(&mut *tx)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query("ALTER TABLE usage_rollups_new RENAME TO usage_rollups")
        .exec(&mut *tx)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

/// Adds any missing integer metric columns to a `usage_rollups` table that already has the new key.
#[cfg(feature = "sqlite")]
async fn add_missing_rollup_columns(
    tx: &mut dyn toasty::Executor,
    existing_cols: &[String],
) -> Result<(), StorageError> {
    for col in INT_METRIC_COLS {
        if !existing_cols.iter().any(|c| c == col) {
            toasty::sql::query(format!(
                "ALTER TABLE \"usage_rollups\" ADD COLUMN \"{col}\" INTEGER NOT NULL DEFAULT 0"
            ))
            .exec(&mut *tx)
            .await
            .map_err(|_| StorageError::Unavailable)?;
        }
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn migrate_usage_rollups_columns(tx: &mut dyn toasty::Executor) -> Result<(), StorageError> {
    let info_rows = toasty::sql::query("PRAGMA table_info(\"usage_rollups\")")
        .exec(&mut *tx)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let (existing_cols, provider_in_pk) = read_rollup_columns(&info_rows)?;
    if provider_in_pk {
        add_missing_rollup_columns(tx, &existing_cols).await
    } else {
        rebuild_rollups_with_provider_pk(tx, &existing_cols).await
    }
}

/// Creates the ops-checkpoint table on a pre-existing sqlite database.
///
/// Like the other additive migrations here, absence of the original
/// `usage_records` table marks a fresh database whose `push_schema` path
/// creates everything; the migration must not preempt it.
#[cfg(feature = "sqlite")]
async fn ensure_ops_checkpoint_table_sqlite(db: &mut Db) -> Result<(), StorageError> {
    let rows = toasty::sql::query("PRAGMA table_info(\"usage_records\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS ops_checkpoints (
            key_id TEXT PRIMARY KEY NOT NULL,
            boot_id TEXT NOT NULL,
            payload TEXT NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}
