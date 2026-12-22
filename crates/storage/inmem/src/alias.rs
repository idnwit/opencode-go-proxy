//! `AliasStore` implementation: alias definitions and their audit trail
//! under one lock, so a mutation and its audit entry apply together.

use ocp_storage_contract::{AliasAuditEntry, AliasChange, AliasStore, StorageError, StoredAlias};

use crate::{InMemoryStorage, state::State};

/// Checks and applies one change with its audit entry; a conflicting change
/// mutates nothing.
fn apply_change(
    state: &mut State,
    change: AliasChange,
    audit: AliasAuditEntry,
) -> Result<(), StorageError> {
    // Audit ids are primary keys in SQL; check before mutating so a reused
    // id fails identically and atomically here.
    if state
        .alias_audit
        .iter()
        .any(|existing| existing.id() == audit.id())
    {
        return Err(StorageError::Conflict);
    }
    let current = state.aliases.get(change.alias_id()).cloned();
    match &change {
        AliasChange::Create(alias) => {
            if current.is_some() {
                return Err(StorageError::Conflict);
            }
            change.check_audit(None, &audit)?;
            let stored = StoredAlias::new(
                alias.id(),
                alias.targets().to_vec(),
                alias.created_at_unix(),
                alias.updated_at_unix(),
            )?
            .with_enabled(alias.enabled(), alias.updated_at_unix())?;
            state.aliases.insert(stored.id().to_owned(), stored);
        }
        AliasChange::Update {
            alias,
            expected_updated_at_unix,
        } => {
            let current = current.ok_or(StorageError::NotFound)?;
            if current.updated_at_unix() != *expected_updated_at_unix {
                return Err(StorageError::Conflict);
            }
            change.check_audit(Some(&current), &audit)?;
            let stored = StoredAlias::new(
                alias.id(),
                alias.targets().to_vec(),
                current.created_at_unix(),
                alias.updated_at_unix(),
            )?
            .with_enabled(alias.enabled(), alias.updated_at_unix())?;
            state.aliases.insert(stored.id().to_owned(), stored);
        }
        AliasChange::Delete {
            id,
            expected_updated_at_unix,
        } => {
            let current = current.ok_or(StorageError::NotFound)?;
            if current.updated_at_unix() != *expected_updated_at_unix {
                return Err(StorageError::Conflict);
            }
            change.check_audit(Some(&current), &audit)?;
            state.aliases.remove(id);
        }
    }
    state.alias_audit.push(audit);
    Ok(())
}

impl AliasStore for InMemoryStorage {
    async fn list_aliases(&self) -> Result<Vec<StoredAlias>, StorageError> {
        self.read(|state| Ok(state.aliases.values().cloned().collect()))
    }

    async fn find_alias(&self, id: &str) -> Result<Option<StoredAlias>, StorageError> {
        self.read(|state| Ok(state.aliases.get(id).cloned()))
    }

    async fn apply_alias_change(
        &self,
        change: AliasChange,
        audit: AliasAuditEntry,
    ) -> Result<(), StorageError> {
        // One write lock covers read-check-write and the audit append: a
        // conflicting change mutates nothing.
        self.write(|state| apply_change(state, change, audit))
    }

    async fn list_alias_audit(&self, id: &str) -> Result<Vec<AliasAuditEntry>, StorageError> {
        self.read(|state| {
            let mut entries: Vec<AliasAuditEntry> = state
                .alias_audit
                .iter()
                .filter(|entry| entry.alias_id() == id)
                .cloned()
                .collect();
            entries.sort_by(|left, right| {
                right
                    .at_unix()
                    .cmp(&left.at_unix())
                    .then_with(|| right.id().cmp(left.id()))
            });
            Ok(entries)
        })
    }
}
