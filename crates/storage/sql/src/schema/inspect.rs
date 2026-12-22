//! Live schema introspection and validation per dialect.

use std::collections::BTreeMap;

use ocp_storage_contract::StorageError;
use toasty::Db;
use toasty::stmt::Value;

use super::specs::TableSpec;
use crate::uri::DatabaseDialect;

pub(super) async fn table_names(
    db: &mut Db,
    dialect: DatabaseDialect,
) -> Result<Vec<String>, StorageError> {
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

pub(super) async fn validate_table(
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
