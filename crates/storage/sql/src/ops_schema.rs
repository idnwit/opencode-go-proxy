//! Ops-checkpoint table spec for the existing-database preflight.

use crate::schema::{ColumnSpec, TableSpec, nn};

/// The ops-checkpoint table, kept beside its persistence and migration code
/// instead of growing the general schema table.
pub(crate) fn ops_table_specs() -> Vec<TableSpec> {
    const OPS_CHECKPOINTS_COLUMNS: [ColumnSpec; 3] = [nn("key_id"), nn("boot_id"), nn("payload")];
    vec![TableSpec {
        name: "ops_checkpoints",
        columns: &OPS_CHECKPOINTS_COLUMNS,
        primary_key: &["key_id"],
        unique: &[],
    }]
}
