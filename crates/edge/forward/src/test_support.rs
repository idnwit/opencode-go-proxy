//! Narrow accessors for cross-crate integration tests.
//!
//! Enabled by the `test-support` feature (or in-crate tests). It exists so
//! test assertions never force production types to widen visibility.

use crate::SharedAliases;

/// Installed alias ids in deterministic order.
pub fn alias_ids(table: &SharedAliases) -> Vec<String> {
    table
        .definitions()
        .iter()
        .map(|definition| definition.id().to_owned())
        .collect()
}
