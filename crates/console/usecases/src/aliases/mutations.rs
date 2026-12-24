//! Alias mutations: validated changes applied with their audit entry in one
//! storage transaction, guarded by compare-and-swap versions.

use ocp_kernel_accounts::UserId;
use ocp_storage_contract::{
    AliasAuditEntry, AliasChange, AliasStore, AliasTarget, KeyPoolStore, MAX_ALIAS_TARGETS,
    StorageError, StoredAlias,
};

use crate::ConsoleError;
use crate::pool::PoolRuntime;

use super::runtime::RuntimeContext;

/// Builds one audit entry for a mutation.
fn audit_entry(
    audit_id: &str,
    admin: &UserId,
    alias_id: &str,
    old_targets: &[AliasTarget],
    new_targets: &[AliasTarget],
    now: u64,
) -> Result<AliasAuditEntry, ConsoleError> {
    AliasAuditEntry::new(
        audit_id,
        alias_id,
        admin.as_str(),
        old_targets.to_vec(),
        new_targets.to_vec(),
        now,
    )
    .map_err(|_| ConsoleError::InvalidInput)
}

/// Maps a storage change failure onto the console error surface.
fn map_change_error(error: StorageError) -> ConsoleError {
    match error {
        StorageError::Conflict => ConsoleError::Conflict,
        StorageError::NotFound => ConsoleError::NotFound,
        StorageError::InvalidInput => ConsoleError::InvalidInput,
        StorageError::Unavailable => ConsoleError::Backend,
    }
}

/// Creates an empty alias draft; targets are edited on the detail page.
///
/// Creation is insert-only: an existing id conflicts and is never
/// overwritten, and the audit entry applies in the same transaction.
pub(crate) async fn create_alias<S>(
    storage: &S,
    providers: &[String],
    admin: &UserId,
    id: &str,
    audit_id: &str,
    now: u64,
) -> Result<(), ConsoleError>
where
    S: AliasStore,
{
    if providers.iter().any(|provider| provider == id) {
        return Err(ConsoleError::InvalidInput);
    }
    let draft =
        StoredAlias::new(id, Vec::new(), now, now).map_err(|_| ConsoleError::InvalidInput)?;
    let audit = audit_entry(audit_id, admin, id, &[], &[], now)?;
    storage
        .apply_alias_change(AliasChange::Create(draft), audit)
        .await
        .map_err(map_change_error)
}

/// Loads one alias or reports `NotFound`.
async fn load_alias<S>(storage: &S, id: &str) -> Result<StoredAlias, ConsoleError>
where
    S: AliasStore,
{
    storage
        .find_alias(id)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .ok_or(ConsoleError::NotFound)
}

/// Applies one target-set change as a compare-and-swap on the version read.
///
/// The next version is strictly newer than the stored one even when two edits
/// land in the same second, so a concurrent editor always conflicts instead of
/// silently overwriting.
pub(super) async fn persist_targets<S>(
    storage: &S,
    alias: &StoredAlias,
    targets: Vec<AliasTarget>,
    audit_id: &str,
    admin: &UserId,
    now: u64,
) -> Result<(), ConsoleError>
where
    S: AliasStore,
{
    let next_version = alias
        .updated_at_unix()
        .checked_add(1)
        .ok_or(ConsoleError::InvalidInput)?
        .max(now);
    let updated = alias
        .with_targets(targets, next_version)
        .map_err(|_| ConsoleError::InvalidInput)?;
    let audit = audit_entry(
        audit_id,
        admin,
        alias.id(),
        alias.targets(),
        updated.targets(),
        now,
    )?;
    storage
        .apply_alias_change(
            AliasChange::Update {
                alias: updated,
                expected_updated_at_unix: alias.updated_at_unix(),
            },
            audit,
        )
        .await
        .map_err(map_change_error)
}

/// Adds one target after checking provider registration, last-known catalog,
/// and duplicate `(provider, model)`.
#[allow(
    clippy::too_many_arguments,
    reason = "one validated target plus the storage, runtime, identity, audit, and clock inputs"
)]
pub(crate) async fn add_target<S>(
    storage: &S,
    pool: &dyn PoolRuntime,
    providers: &[String],
    admin: &UserId,
    id: &str,
    target: AliasTarget,
    audit_id: &str,
    now: u64,
) -> Result<(), ConsoleError>
where
    S: KeyPoolStore + AliasStore,
{
    let runtime = RuntimeContext::gather(storage, pool, providers, now).await?;
    if !runtime.is_registered_provider(target.provider()) {
        return Err(ConsoleError::InvalidInput);
    }
    if !runtime.model_known(target.provider(), target.model()) {
        return Err(ConsoleError::InvalidInput);
    }
    let alias = load_alias(storage, id).await?;
    if alias.targets().len() >= MAX_ALIAS_TARGETS {
        return Err(ConsoleError::InvalidInput);
    }
    if alias.targets().iter().any(|existing| {
        existing.provider() == target.provider() && existing.model() == target.model()
    }) {
        return Err(ConsoleError::Conflict);
    }
    let mut targets = alias.targets().to_vec();
    targets.push(target);
    persist_targets(storage, &alias, targets, audit_id, admin, now).await
}

/// Applies one edit to the target matching `(provider, model)`.
#[allow(
    clippy::too_many_arguments,
    reason = "target identity, edit, storage, identity, audit, and clock inputs"
)]
pub(crate) async fn edit_target<S>(
    storage: &S,
    admin: &UserId,
    id: &str,
    provider: &str,
    model: &str,
    edit: impl Fn(&AliasTarget) -> AliasTarget,
    audit_id: &str,
    now: u64,
) -> Result<(), ConsoleError>
where
    S: AliasStore,
{
    let alias = load_alias(storage, id).await?;
    let mut found = false;
    let targets: Vec<AliasTarget> = alias
        .targets()
        .iter()
        .map(|target| {
            if target.provider() == provider && target.model() == model {
                found = true;
                edit(target)
            } else {
                target.clone()
            }
        })
        .collect();
    if !found {
        return Err(ConsoleError::NotFound);
    }
    persist_targets(storage, &alias, targets, audit_id, admin, now).await
}

/// Removes one target; removing the last target leaves a draft.
#[allow(
    clippy::too_many_arguments,
    reason = "target identity, storage, identity, audit, and clock inputs"
)]
pub(crate) async fn remove_target<S>(
    storage: &S,
    admin: &UserId,
    id: &str,
    provider: &str,
    model: &str,
    audit_id: &str,
    now: u64,
) -> Result<(), ConsoleError>
where
    S: AliasStore,
{
    let alias = load_alias(storage, id).await?;
    let targets: Vec<AliasTarget> = alias
        .targets()
        .iter()
        .filter(|target| target.provider() != provider || target.model() != model)
        .cloned()
        .collect();
    if targets.len() == alias.targets().len() {
        return Err(ConsoleError::NotFound);
    }
    persist_targets(storage, &alias, targets, audit_id, admin, now).await
}

/// Flips the enabled flag without touching targets.
///
/// The change rides the same compare-and-swap update path as target edits:
/// the audit entry records the unchanged target set, and a no-op flip is a
/// success without a version bump or audit row.
pub(crate) async fn set_enabled<S>(
    storage: &S,
    admin: &UserId,
    id: &str,
    enabled: bool,
    audit_id: &str,
    now: u64,
) -> Result<(), ConsoleError>
where
    S: AliasStore,
{
    let alias = load_alias(storage, id).await?;
    if alias.enabled() == enabled {
        return Ok(());
    }
    let next_version = alias
        .updated_at_unix()
        .checked_add(1)
        .ok_or(ConsoleError::InvalidInput)?
        .max(now);
    let updated = alias
        .with_enabled(enabled, next_version)
        .map_err(|_| ConsoleError::InvalidInput)?;
    let audit = audit_entry(
        audit_id,
        admin,
        alias.id(),
        alias.targets(),
        updated.targets(),
        now,
    )?;
    storage
        .apply_alias_change(
            AliasChange::Update {
                alias: updated,
                expected_updated_at_unix: alias.updated_at_unix(),
            },
            audit,
        )
        .await
        .map_err(map_change_error)
}

/// Deletes one alias and audits the removal of its target set in the same
/// transaction, comparing the version the page rendered.
pub(crate) async fn delete_alias<S>(
    storage: &S,
    admin: &UserId,
    id: &str,
    audit_id: &str,
    now: u64,
) -> Result<(), ConsoleError>
where
    S: AliasStore,
{
    let alias = load_alias(storage, id).await?;
    let audit = audit_entry(audit_id, admin, id, alias.targets(), &[], now)?;
    storage
        .apply_alias_change(
            AliasChange::Delete {
                id: id.to_owned(),
                expected_updated_at_unix: alias.updated_at_unix(),
            },
            audit,
        )
        .await
        .map_err(map_change_error)
}
