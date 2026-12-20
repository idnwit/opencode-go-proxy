//! Additive schema migrations for pre-existing databases.
//!
//! `push_schema` creates the full schema on fresh databases; everything
//! here reconciles databases written by older versions. Migrations are
//! additive and idempotent: they run at every boot before preflight and
//! converge the schema instead of versioning it. The sqlite path owns the
//! general column/table machinery; remote dialects currently migrate only
//! single additive tables whose absence marks the pre-upgrade state.

use ocp_storage_contract::StorageError;
use toasty::Db;

#[cfg(any(feature = "postgresql", feature = "mysql"))]
use crate::uri::DatabaseDialect;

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
    ensure_timeseries_tables(db).await?;
    ensure_ops_checkpoint_table_sqlite(db).await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn ensure_bool_column(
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
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;

    migrate_usage_rollups_columns(db).await?;

    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_usage_rollups_by_user_id ON usage_rollups (user_id)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS usage_rollup_batches (
            batch_id TEXT PRIMARY KEY NOT NULL,
            delta_count INTEGER NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

/// Adds one missing text-flavored column to a pre-existing table.
///
/// `provider` is not nullable and backfills the default provider id so
/// pre-upgrade keys route exactly as before; `config_json` is nullable and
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
async fn ensure_timeseries_tables(db: &mut Db) -> Result<(), StorageError> {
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
fn read_rollup_columns(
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
fn rollup_select_exprs(existing_cols: &[String]) -> String {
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
#[cfg(feature = "sqlite")]
async fn rebuild_rollups_with_provider_pk(
    db: &mut Db,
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
    .exec(db)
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
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query("DROP TABLE usage_rollups")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query("ALTER TABLE usage_rollups_new RENAME TO usage_rollups")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

/// Adds any missing integer metric columns to a `usage_rollups` table that already has the new key.
#[cfg(feature = "sqlite")]
async fn add_missing_rollup_columns(
    db: &mut Db,
    existing_cols: &[String],
) -> Result<(), StorageError> {
    for col in INT_METRIC_COLS {
        if !existing_cols.iter().any(|c| c == col) {
            toasty::sql::query(format!(
                "ALTER TABLE \"usage_rollups\" ADD COLUMN \"{col}\" INTEGER NOT NULL DEFAULT 0"
            ))
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
        }
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn migrate_usage_rollups_columns(db: &mut Db) -> Result<(), StorageError> {
    let info_rows = toasty::sql::query("PRAGMA table_info(\"usage_rollups\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let (existing_cols, provider_in_pk) = read_rollup_columns(&info_rows)?;
    if provider_in_pk {
        add_missing_rollup_columns(db, &existing_cols).await
    } else {
        rebuild_rollups_with_provider_pk(db, &existing_cols).await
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

/// Creates the ops-checkpoint table on a pre-existing remote database.
///
/// Remote dialects have no general column-migration machinery here — the
/// sqlite path owns that — but a single additive table is portable DDL:
/// absence is the only pre-upgrade state, and `IF NOT EXISTS` keeps boot
/// idempotent. MySQL primary keys cannot be `TEXT`, so the key column is
/// bounded `VARCHAR(191)` there, matching the model annotation. A fresh
/// database must reach `push_schema` through the `Fresh` preflight path,
/// which the presence of any table would suppress, so the migration only
/// runs when the original `usage_records` table already exists.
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
/// default provider id so pre-upgrade keys route exactly as before, and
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
