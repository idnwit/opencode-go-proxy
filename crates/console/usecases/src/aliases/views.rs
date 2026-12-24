//! Alias page assembly over stored definitions and last-known runtime facts.

use ocp_kernel_keypool::UnixSeconds;
use ocp_storage_contract::{AliasStore, AliasTarget, KeyPoolStore, StoredAlias};

use crate::ConsoleError;
use crate::pool::PoolRuntime;

use super::runtime::RuntimeContext;
use super::types::{
    AdminAliasView, AdminAliasesView, AliasAuditRow, AliasRow, AliasTargetRow, ProviderModels,
    TargetAvailability, format_targets,
};

/// Builds the target rows with effective shares over last-known availability.
fn target_rows(targets: &[AliasTarget], runtime: &RuntimeContext) -> Vec<AliasTargetRow> {
    let availability: Vec<(TargetAvailability, &'static str)> = targets
        .iter()
        .map(|target| runtime.availability(target))
        .collect();
    let total: u64 = targets
        .iter()
        .zip(&availability)
        .filter(|(target, (state, _))| {
            target.weight() > 0 && *state != TargetAvailability::Unavailable
        })
        .map(|(target, _)| u64::from(target.weight()))
        .sum();
    targets
        .iter()
        .zip(availability)
        .map(|(target, (availability, note))| AliasTargetRow {
            provider: target.provider().to_owned(),
            model: target.model().to_owned(),
            weight: target.weight(),
            native_stop: target.native_stop(),
            effective_share: effective_share(target.weight(), availability, total),
            availability,
            availability_note: note,
            pinned_sessions: runtime.pinned(target.provider()),
        })
        .collect()
}

/// Share of the renormalized available weight; `None` drains, `0` covers
/// unavailable or fully drained sets.
fn effective_share(weight: u32, availability: TargetAvailability, total: u64) -> Option<u8> {
    if weight == 0 {
        return None;
    }
    if availability == TargetAvailability::Unavailable || total == 0 {
        return Some(0);
    }
    Some(
        u8::try_from(
            (u64::from(weight) * 100 + total / 2)
                .checked_div(total)
                .unwrap_or(0)
                .min(100),
        )
        .unwrap_or(100),
    )
}

fn availability_summary(rows: &[AliasTargetRow]) -> String {
    if rows.is_empty() {
        return "no targets".to_owned();
    }
    let available = rows
        .iter()
        .filter(|row| row.availability == TargetAvailability::Available)
        .count();
    let unknown = rows
        .iter()
        .filter(|row| row.availability == TargetAvailability::Unknown)
        .count();
    let mut summary = format!("{available} of {} available", rows.len());
    if unknown > 0 {
        summary.push_str(&format!(" · {unknown} unknown"));
    }
    summary
}

fn alias_row(alias: &StoredAlias, runtime: &RuntimeContext) -> AliasRow {
    let targets = target_rows(alias.targets(), runtime);
    AliasRow {
        id: alias.id().to_owned(),
        availability_summary: availability_summary(&targets),
        shadowed: runtime.shadowed(alias.id()),
        pinned_sessions: runtime.pinned_for_targets(alias.targets()),
        is_draft: alias.is_draft(),
        enabled: alias.enabled(),
        targets,
    }
}

/// Assembles the alias list page.
pub(crate) async fn aliases_view<S>(
    storage: &S,
    pool: &dyn PoolRuntime,
    providers: &[String],
    now: UnixSeconds,
) -> Result<AdminAliasesView, ConsoleError>
where
    S: KeyPoolStore + AliasStore,
{
    let runtime = RuntimeContext::gather(storage, pool, providers, now).await?;
    let aliases = storage
        .list_aliases()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let rows: Vec<AliasRow> = aliases
        .iter()
        .map(|alias| alias_row(alias, &runtime))
        .collect();
    Ok(AdminAliasesView {
        alias_count: rows.len(),
        target_count: rows.iter().map(|row| row.targets.len()).sum(),
        shadowing_count: rows.iter().filter(|row| !row.shadowed.is_empty()).count(),
        sticky_total: runtime.sticky_total(),
        last_known: pool.last_known(),
        rows,
    })
}

/// Assembles one alias detail page; `NotFound` when the id does not exist.
pub(crate) async fn alias_detail<S>(
    storage: &S,
    pool: &dyn PoolRuntime,
    providers: &[String],
    id: &str,
    now: UnixSeconds,
) -> Result<AdminAliasView, ConsoleError>
where
    S: KeyPoolStore + AliasStore,
{
    let alias = storage
        .find_alias(id)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .ok_or(ConsoleError::NotFound)?;
    let runtime = RuntimeContext::gather(storage, pool, providers, now).await?;
    let targets = target_rows(alias.targets(), &runtime);
    let provider_models = providers
        .iter()
        .map(|provider| ProviderModels {
            provider: provider.clone(),
            models: runtime.models_of(provider),
        })
        .collect();
    let audit = storage
        .list_alias_audit(id)
        .await
        .map_err(|_| ConsoleError::Backend)?
        .into_iter()
        .map(|entry| AliasAuditRow {
            at_unix: entry.at_unix(),
            admin_id: entry.admin_id().to_owned(),
            old_targets: format_targets(entry.old_targets()),
            new_targets: format_targets(entry.new_targets()),
        })
        .collect();
    Ok(AdminAliasView {
        id: alias.id().to_owned(),
        created_at_unix: alias.created_at_unix(),
        updated_at_unix: alias.updated_at_unix(),
        shadowed: runtime.shadowed(alias.id()),
        pinned_sessions: runtime.pinned_for_targets(alias.targets()),
        providers: provider_models,
        targets,
        audit,
        last_known: pool.last_known(),
        is_draft: alias.is_draft(),
        enabled: alias.enabled(),
    })
}

/// Returns every catalog or provider id the candidate alias id overlaps.
pub(crate) async fn shadowed_ids<S>(
    storage: &S,
    pool: &dyn PoolRuntime,
    providers: &[String],
    id: &str,
    now: UnixSeconds,
) -> Result<Vec<String>, ConsoleError>
where
    S: KeyPoolStore,
{
    let runtime = RuntimeContext::gather(storage, pool, providers, now).await?;
    Ok(runtime.shadowed(id))
}
