//! Preflight for existing database files: exact tables, columns, nullability,
//! primary keys, and required unique constraints.

use ocp_storage_contract::StorageError;
use toasty::Db;
use toasty::stmt::Value;

/// Result of inspecting an opened database file's schema.
pub(crate) enum SchemaState {
    /// No user tables exist; the caller may create the schema.
    Fresh,
    /// The exact expected schema with required constraints is present.
    Ready,
}

struct ColumnSpec {
    name: &'static str,
    not_null: bool,
}

struct TableSpec {
    name: &'static str,
    columns: &'static [ColumnSpec],
    primary_key: &'static [&'static str],
    unique: &'static [&'static [&'static str]],
}

const fn nn(name: &'static str) -> ColumnSpec {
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

const UPSTREAM_KEY_COLUMNS: [ColumnSpec; 8] = [
    nn("id"),
    nn("secret"),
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

const TABLE_SPECS: [TableSpec; 9] = [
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
];

/// Validates an opened database file or reports it is fresh.
pub(crate) async fn preflight(db: &mut Db) -> Result<SchemaState, StorageError> {
    let names = table_names(db).await?;
    if names.is_empty() {
        return Ok(SchemaState::Fresh);
    }
    if names.len() != TABLE_SPECS.len()
        || TABLE_SPECS
            .iter()
            .any(|spec| !names.iter().any(|name| name == spec.name))
    {
        return Err(StorageError::Unavailable);
    }
    for spec in &TABLE_SPECS {
        validate_table(db, spec).await?;
    }
    Ok(SchemaState::Ready)
}

async fn table_names(db: &mut Db) -> Result<Vec<String>, StorageError> {
    let rows = toasty::sql::query(
        "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
    )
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

async fn table_columns(db: &mut Db, table: &str) -> Result<Vec<ColumnInfo>, StorageError> {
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
        let not_null = as_i64(fields.get(3))? != 0;
        let pk_order = as_i64(fields.get(5))?;
        columns.push(ColumnInfo {
            name,
            not_null,
            pk_order,
        });
    }
    Ok(columns)
}

fn as_i64(value: Option<&Value>) -> Result<i64, StorageError> {
    match value {
        Some(Value::I64(value)) => Ok(*value),
        _ => Err(StorageError::Unavailable),
    }
}

async fn validate_table(db: &mut Db, spec: &TableSpec) -> Result<(), StorageError> {
    let columns = table_columns(db, spec.name).await?;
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
        if !has_unique_index(db, spec.name, required).await? {
            return Err(StorageError::Unavailable);
        }
    }
    Ok(())
}

async fn has_unique_index(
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
