//! Preflight for existing database files: exact tables, columns, nullability,
//! primary keys, and required unique constraints.

mod inspect;
mod specs;

use ocp_storage_contract::StorageError;
use toasty::Db;

use crate::uri::DatabaseDialect;
use inspect::{table_names, validate_table};
use specs::table_specs;

pub(crate) use specs::{ColumnSpec, TableSpec, nn};

/// Result of inspecting an opened database file's schema.
pub(crate) enum SchemaState {
    /// No user tables exist; the caller may create the schema.
    Fresh,
    /// The exact expected schema with required constraints is present.
    Ready,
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
