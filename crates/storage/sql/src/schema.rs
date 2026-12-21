//! Preflight for existing database files: exact tables, columns, nullability,
//! primary keys, and required unique constraints.

use std::collections::BTreeMap;

use ocp_storage_contract::StorageError;
use toasty::Db;
use toasty::stmt::Value;

use crate::uri::DatabaseDialect;

/// Result of inspecting an opened database file's schema.
pub(crate) enum SchemaState {
    /// No user tables exist; the caller may create the schema.
    Fresh,
    /// The exact expected schema with required constraints is present.
    Ready,
}

pub(crate) struct ColumnSpec {
    pub(crate) name: &'static str,
    pub(crate) not_null: bool,
}

pub(crate) struct TableSpec {
    pub(crate) name: &'static str,
    pub(crate) columns: &'static [ColumnSpec],
    pub(crate) primary_key: &'static [&'static str],
    pub(crate) unique: &'static [&'static [&'static str]],
}

pub(crate) const fn nn(name: &'static str) -> ColumnSpec {
    ColumnSpec {
        name,
        not_null: true,
    }
}

const fn nullable(name: &'static str) -> ColumnSpec {
    ColumnSpec {
        name,
        not_null: false,
    }
}

const MEMBERS_COLUMNS: [ColumnSpec; 7] = [
    nn("id"),
    nn("clerk_subject"),
    nn("email"),
    nn("display_name"),
    nn("role"),
    nn("enabled"),
    nn("trace_enabled"),
];

const TOKENS_COLUMNS: [ColumnSpec; 8] = [
    nn("id"),
    nn("owner_id"),
    nn("name"),
    nn("hash"),
    nn("status"),
    nn("created_at_unix"),
    nullable("last_used_at_unix"),
    nn("trace_enabled"),
];

const PRIVATE_POLICY_COLUMNS: [ColumnSpec; 2] = [nn("user_id"), nn("policy")];

const TEAMS_COLUMNS: [ColumnSpec; 4] = [nn("id"), nn("name"), nn("policy"), nn("created_at_unix")];

const MEMBERSHIP_COLUMNS: [ColumnSpec; 3] = [nn("team_id"), nn("user_id"), nn("created_at_unix")];

const USAGE_COLUMNS: [ColumnSpec; 19] = [
    nn("id"),
    nn("timestamp_unix_ms"),
    nn("user_id"),
    nn("downstream_key_id"),
    nn("upstream_key_id"),
    nn("session_id"),
    nn("protocol"),
    nullable("model"),
    nullable("input_tokens"),
    nullable("output_tokens"),
    nullable("reasoning_tokens"),
    nullable("cache_read_tokens"),
    nullable("cache_write_tokens"),
    nullable("cost_micro_usd"),
    nullable("billing_source"),
    nullable("allowance"),
    nn("status"),
    nullable("first_byte_ms"),
    nn("total_ms"),
];

const UPSTREAM_KEY_COLUMNS: [ColumnSpec; 10] = [
    nn("id"),
    nn("secret"),
    nn("provider"),
    nullable("config_json"),
    nn("enabled"),
    nn("free_models_enabled"),
    nn("trace_enabled"),
    nn("created_at_unix"),
    nn("last_enabled_at_unix"),
    nullable("disable_cause"),
];

const USAGE_ROLLUPS_COLUMNS: [ColumnSpec; 22] = [
    nn("utc_day"),
    nn("user_id"),
    nn("downstream_key_id"),
    nn("provider"),
    nn("model"),
    nn("protocol"),
    nn("requests"),
    nn("incomplete_requests"),
    nn("failed_requests"),
    nn("input_tokens"),
    nn("output_tokens"),
    nn("reasoning_tokens"),
    nn("cache_read_tokens"),
    nn("cache_write_tokens"),
    nn("cost_micro_usd"),
    nn("allowance"),
    nn("first_byte_ms_sum"),
    nn("first_byte_count"),
    nn("total_ms_sum"),
    nn("gen_ms_sum"),
    nn("gen_output_tokens"),
    nn("cost_known_requests"),
];

const USAGE_ROLLUP_BATCHES_COLUMNS: [ColumnSpec; 2] = [nn("batch_id"), nn("delta_count")];

const TS_SERIES_COLUMNS: [ColumnSpec; 4] = [
    nn("series_id"),
    nn("metric"),
    nn("canonical_key"),
    nn("labels_encoded"),
];

const TS_SAMPLES_COLUMNS: [ColumnSpec; 7] = [
    nn("resolution"),
    nn("bucket_ts"),
    nn("series_id"),
    nn("kind"),
    nn("count"),
    nn("counter_value"),
    nn("payload"),
];

const TS_BATCHES_COLUMNS: [ColumnSpec; 3] =
    [nn("batch_id"), nn("ingested_at_unix_s"), nn("point_count")];

fn table_specs() -> Vec<TableSpec> {
    let mut specs = vec![
        TableSpec {
            name: "members",
            columns: &MEMBERS_COLUMNS,
            primary_key: &["id"],
            unique: &[],
        },
        TableSpec {
            name: "tokens",
            columns: &TOKENS_COLUMNS,
            primary_key: &["id"],
            unique: &[&["hash"]],
        },
        TableSpec {
            name: "private_policies",
            columns: &PRIVATE_POLICY_COLUMNS,
            primary_key: &["user_id"],
            unique: &[],
        },
        TableSpec {
            name: "teams",
            columns: &TEAMS_COLUMNS,
            primary_key: &["id"],
            unique: &[&["name"]],
        },
        TableSpec {
            name: "memberships",
            columns: &MEMBERSHIP_COLUMNS,
            primary_key: &["team_id", "user_id"],
            unique: &[],
        },
        TableSpec {
            name: "usage_records",
            columns: &USAGE_COLUMNS,
            primary_key: &["id"],
            unique: &[],
        },
        TableSpec {
            name: "upstream_keys",
            columns: &UPSTREAM_KEY_COLUMNS,
            primary_key: &["id"],
            unique: &[&["secret"]],
        },
        TableSpec {
            name: "usage_rollups",
            columns: &USAGE_ROLLUPS_COLUMNS,
            primary_key: &[
                "utc_day",
                "user_id",
                "downstream_key_id",
                "provider",
                "model",
                "protocol",
            ],
            unique: &[],
        },
        TableSpec {
            name: "usage_rollup_batches",
            columns: &USAGE_ROLLUP_BATCHES_COLUMNS,
            primary_key: &["batch_id"],
            unique: &[],
        },
        TableSpec {
            name: "ts_series",
            columns: &TS_SERIES_COLUMNS,
            primary_key: &["series_id"],
            unique: &[],
        },
        TableSpec {
            name: "ts_samples",
            columns: &TS_SAMPLES_COLUMNS,
            primary_key: &["resolution", "bucket_ts", "series_id"],
            unique: &[],
        },
        TableSpec {
            name: "ts_batches",
            columns: &TS_BATCHES_COLUMNS,
            primary_key: &["batch_id"],
            unique: &[],
        },
    ];
    specs.extend(crate::alias_migrate::alias_table_specs());
    specs.extend(crate::ops_schema::ops_table_specs());
    specs
}

/// Validates an opened database schema or reports it is fresh.
pub(crate) async fn preflight(
    db: &mut Db,
    dialect: DatabaseDialect,
) -> Result<SchemaState, StorageError> {
    let names = table_names(db, dialect).await?;
    if names.is_empty() {
        return Ok(SchemaState::Fresh);
    }
    let specs = table_specs();
    if names.len() != specs.len()
        || specs
            .iter()
            .any(|spec| !names.iter().any(|name| name == spec.name))
    {
        return Err(StorageError::Unavailable);
    }
    for spec in &specs {
        validate_table(db, dialect, spec).await?;
    }
    Ok(SchemaState::Ready)
}

async fn table_names(db: &mut Db, dialect: DatabaseDialect) -> Result<Vec<String>, StorageError> {
    let sql = match dialect {
        DatabaseDialect::Sqlite => {
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'"
        }
        DatabaseDialect::Postgres => {
            "SELECT table_name::text FROM information_schema.tables WHERE table_schema = current_schema() AND table_type = 'BASE TABLE'"
        }
        DatabaseDialect::Mysql => {
            "SELECT table_name FROM information_schema.tables WHERE table_schema = DATABASE() AND table_type = 'BASE TABLE'"
        }
    };
    let rows = toasty::sql::query(sql)
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let mut names = Vec::with_capacity(rows.len());
    for row in rows {
        let value = row
            .as_record()
            .and_then(|record| record.as_slice().first())
            .ok_or(StorageError::Unavailable)?;
        names.push(value.as_str().ok_or(StorageError::Unavailable)?.to_owned());
    }
    Ok(names)
}

struct ColumnInfo {
    name: String,
    not_null: bool,
    pk_order: i64,
}

async fn table_columns(
    db: &mut Db,
    dialect: DatabaseDialect,
    table: &str,
) -> Result<Vec<ColumnInfo>, StorageError> {
    match dialect {
        DatabaseDialect::Sqlite => table_columns_sqlite(db, table).await,
        DatabaseDialect::Postgres => {
            let sql = format!(
                "SELECT c.column_name::text, (c.is_nullable = 'NO') AS not_null, COALESCE(k.ordinal_position, 0)::bigint AS pk_order \
                 FROM information_schema.columns c \
                 LEFT JOIN information_schema.table_constraints tc \
                   ON tc.table_schema = c.table_schema AND tc.table_name = c.table_name AND tc.constraint_type = 'PRIMARY KEY' \
                 LEFT JOIN information_schema.key_column_usage k \
                   ON k.constraint_name = tc.constraint_name AND k.table_schema = tc.table_schema AND k.column_name = c.column_name \
                 WHERE c.table_schema = current_schema() AND c.table_name = '{table}'"
            );
            table_columns_info_schema(db, sql).await
        }
        DatabaseDialect::Mysql => {
            let sql = format!(
                "SELECT c.column_name, (c.is_nullable = 'NO') AS not_null, CAST(COALESCE(s.seq_in_index, 0) AS SIGNED) AS pk_order \
                 FROM information_schema.columns c \
                 LEFT JOIN information_schema.statistics s \
                   ON s.table_schema = c.table_schema AND s.table_name = c.table_name AND s.column_name = c.column_name AND s.index_name = 'PRIMARY' \
                 WHERE c.table_schema = DATABASE() AND c.table_name = '{table}'"
            );
            table_columns_info_schema(db, sql).await
        }
    }
}

async fn table_columns_sqlite(db: &mut Db, table: &str) -> Result<Vec<ColumnInfo>, StorageError> {
    let rows = toasty::sql::query(format!("PRAGMA table_info(\"{table}\")"))
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let mut columns = Vec::with_capacity(rows.len());
    for row in rows {
        let fields = row
            .as_record()
            .map(|record| record.as_slice())
            .ok_or(StorageError::Unavailable)?;
        let name = fields
            .get(1)
            .and_then(Value::as_str)
            .ok_or(StorageError::Unavailable)?
            .to_owned();
        let not_null = as_bool(fields.get(3))?;
        let pk_order = as_i64(fields.get(5))?;
        columns.push(ColumnInfo {
            name,
            not_null,
            pk_order,
        });
    }
    Ok(columns)
}

async fn table_columns_info_schema(
    db: &mut Db,
    sql: String,
) -> Result<Vec<ColumnInfo>, StorageError> {
    let rows = toasty::sql::query(sql)
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let mut columns = Vec::with_capacity(rows.len());
    for row in rows {
        let fields = row
            .as_record()
            .map(|record| record.as_slice())
            .ok_or(StorageError::Unavailable)?;
        let name = fields
            .first()
            .and_then(Value::as_str)
            .ok_or(StorageError::Unavailable)?
            .to_owned();
        let not_null = as_bool(fields.get(1))?;
        let pk_order = as_i64(fields.get(2))?;
        columns.push(ColumnInfo {
            name,
            not_null,
            pk_order,
        });
    }
    Ok(columns)
}

fn as_bool(value: Option<&Value>) -> Result<bool, StorageError> {
    match value {
        Some(Value::Bool(v)) => Ok(*v),
        _ => Ok(as_i64(value)? != 0),
    }
}

fn as_i64(value: Option<&Value>) -> Result<i64, StorageError> {
    match value {
        Some(Value::I8(v)) => Ok(i64::from(*v)),
        Some(Value::I16(v)) => Ok(i64::from(*v)),
        Some(Value::I32(v)) => Ok(i64::from(*v)),
        Some(Value::I64(v)) => Ok(*v),
        Some(Value::U8(v)) => Ok(i64::from(*v)),
        Some(Value::U16(v)) => Ok(i64::from(*v)),
        Some(Value::U32(v)) => Ok(i64::from(*v)),
        Some(Value::U64(v)) => i64::try_from(*v).map_err(|_| StorageError::Unavailable),
        _ => Err(StorageError::Unavailable),
    }
}

async fn validate_table(
    db: &mut Db,
    dialect: DatabaseDialect,
    spec: &TableSpec,
) -> Result<(), StorageError> {
    let columns = table_columns(db, dialect, spec.name).await?;
    if columns.len() != spec.columns.len() {
        return Err(StorageError::Unavailable);
    }
    for expected in spec.columns {
        let actual = columns
            .iter()
            .find(|column| column.name == expected.name)
            .ok_or(StorageError::Unavailable)?;
        if actual.not_null != expected.not_null {
            return Err(StorageError::Unavailable);
        }
    }
    let mut pk: Vec<(i64, &str)> = columns
        .iter()
        .filter(|column| column.pk_order > 0)
        .map(|column| (column.pk_order, column.name.as_str()))
        .collect();
    pk.sort_by_key(|(order, _)| *order);
    let pk: Vec<&str> = pk.into_iter().map(|(_, name)| name).collect();
    if pk != spec.primary_key {
        return Err(StorageError::Unavailable);
    }
    for required in spec.unique {
        if !has_unique_index(db, dialect, spec.name, required).await? {
            return Err(StorageError::Unavailable);
        }
    }
    Ok(())
}

async fn has_unique_index(
    db: &mut Db,
    dialect: DatabaseDialect,
    table: &str,
    columns: &[&str],
) -> Result<bool, StorageError> {
    match dialect {
        DatabaseDialect::Sqlite => has_unique_index_sqlite(db, table, columns).await,
        DatabaseDialect::Postgres => {
            let sql = format!(
                "SELECT i.relname::text AS index_name, a.attname::text AS column_name \
                 FROM pg_class t \
                 JOIN pg_namespace n ON n.oid = t.relnamespace \
                 JOIN pg_index ix ON ix.indrelid = t.oid \
                 JOIN pg_class i ON i.oid = ix.indexrelid \
                 JOIN LATERAL unnest(ix.indkey) WITH ORDINALITY AS k(attnum, ord) ON true \
                 JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum \
                 WHERE n.nspname = current_schema() \
                   AND t.relname = '{table}' \
                   AND ix.indisunique = true \
                   AND ix.indpred IS NULL \
                 ORDER BY i.relname, k.ord"
            );
            has_unique_index_grouped(db, sql, columns).await
        }
        DatabaseDialect::Mysql => {
            let sql = format!(
                "SELECT index_name, column_name \
                 FROM information_schema.statistics \
                 WHERE table_schema = DATABASE() \
                   AND table_name = '{table}' \
                   AND non_unique = 0 \
                 ORDER BY index_name, seq_in_index"
            );
            has_unique_index_grouped(db, sql, columns).await
        }
    }
}

async fn has_unique_index_grouped(
    db: &mut Db,
    sql: String,
    columns: &[&str],
) -> Result<bool, StorageError> {
    let rows = toasty::sql::query(sql)
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let mut by_index: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for row in rows {
        let fields = row
            .as_record()
            .map(|record| record.as_slice())
            .ok_or(StorageError::Unavailable)?;
        let index_name = fields
            .first()
            .and_then(Value::as_str)
            .ok_or(StorageError::Unavailable)?
            .to_owned();
        let column_name = fields
            .get(1)
            .and_then(Value::as_str)
            .ok_or(StorageError::Unavailable)?
            .to_owned();
        by_index.entry(index_name).or_default().push(column_name);
    }
    Ok(by_index.values().any(|idx_cols| idx_cols == columns))
}

async fn has_unique_index_sqlite(
    db: &mut Db,
    table: &str,
    columns: &[&str],
) -> Result<bool, StorageError> {
    let rows = toasty::sql::query(format!("PRAGMA index_list(\"{table}\")"))
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    for row in rows {
        let fields = row
            .as_record()
            .map(|record| record.as_slice())
            .ok_or(StorageError::Unavailable)?;
        let unique = as_i64(fields.get(2))? != 0;
        let partial = as_i64(fields.get(4))? != 0;
        if !unique || partial {
            continue;
        }
        let name = fields
            .get(1)
            .and_then(Value::as_str)
            .ok_or(StorageError::Unavailable)?;
        let quoted = name.replace('"', "\"\"");
        let index_rows = toasty::sql::query(format!("PRAGMA index_info(\"{quoted}\")"))
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
        let mut index_columns = Vec::with_capacity(index_rows.len());
        for index_row in index_rows {
            let index_fields = index_row
                .as_record()
                .map(|record| record.as_slice())
                .ok_or(StorageError::Unavailable)?;
            let column = index_fields
                .get(2)
                .and_then(Value::as_str)
                .ok_or(StorageError::Unavailable)?;
            index_columns.push(column.to_owned());
        }
        if index_columns == columns {
            return Ok(true);
        }
    }
    Ok(false)
}
