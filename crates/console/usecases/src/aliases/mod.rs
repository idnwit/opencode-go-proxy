//! Model-alias console assembly and mutations, per
//! `docs/specs/console/08-model-aliases.md`.
//!
//! Views join stored alias definitions with the account core's last-known
//! pool runtime registry: availability pills, effective shares, and pinned
//! session counts never poll upstream and render `—` when the proxy has not
//! reported yet. Mutations validate the whole definition, apply the change and
//! its audit entry in one storage transaction, and never overwrite a
//! concurrent editor's version.

mod mutations;
mod runtime;
mod types;
mod views;

pub(crate) use mutations::{
    add_target, create_alias, delete_alias, remove_target, set_enabled, set_target_weight,
};
pub use types::{
    AdminAliasView, AdminAliasesView, AliasAuditRow, AliasRow, AliasTargetRow, ProviderModels,
    TargetAvailability,
};
pub(crate) use views::{alias_detail, aliases_view, shadowed_ids};

#[cfg(test)]
mod tests;
