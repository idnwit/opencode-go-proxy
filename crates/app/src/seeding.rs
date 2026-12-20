//! Atomic boot-time upstream key seeding for the console service.

use std::collections::HashSet;

use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};

use crate::AppError;
use crate::system::now_unix_seconds;

/// Seeds configured keys under positional reserved ids `boot-key-1..N`.
///
/// The whole plan validates before any write: duplicate configured secrets
/// and secrets already stored under a different id fail closed with no
/// mutation. Valid writes apply as one atomic batch. Re-seeding an existing
/// reserved id refreshes key material while preserving stored enablement,
/// last-enablement instant, and disable cause. Removing an entry leaves its
/// stored key untouched; operators disable keys through `/admin/pool`.
pub(crate) async fn seed_boot_keys<S>(keys: &[String], storage: &S) -> Result<(), AppError>
where
    S: KeyPoolStore,
{
    if keys.is_empty() {
        return Ok(());
    }
    let now = now_unix_seconds();
    let existing = storage.list_upstream_keys().await.map_err(|error| {
        tracing::warn!(error = ?error, "seeding: list_upstream_keys failed");
        seeding_failed()
    })?;
    let desired = build_boot_plan(&existing, keys, now).map_err(|error| {
        tracing::warn!(error = ?error, "seeding: plan construction failed");
        error
    })?;
    storage
        .upsert_upstream_keys(&desired)
        .await
        .map_err(|error| {
            tracing::warn!(error = ?error, "seeding: upsert failed");
            seeding_failed()
        })?;
    Ok(())
}

/// Validates the full boot seeding plan against stored records.
fn build_boot_plan(
    existing: &[StoredUpstreamKey],
    secrets: &[String],
    now: u64,
) -> Result<Vec<StoredUpstreamKey>, AppError> {
    let mut seen = HashSet::new();
    let mut plan = Vec::with_capacity(secrets.len());
    for (index, secret) in secrets.iter().enumerate() {
        let id = KeyId::new(format!("boot-key-{}", index + 1));
        let duplicate = !seen.insert(secret.as_str());
        let collision = existing
            .iter()
            .any(|key| key.id() != &id && key.secret().expose() == secret);
        if duplicate || collision {
            return Err(seeding_failed());
        }
        plan.push(plan_record(existing, id, secret, now));
    }
    Ok(plan)
}

/// The planned record for one positional boot key: re-seeding an existing
/// reserved id refreshes key material while preserving stored enablement,
/// last-enablement instant, and disable cause; a fresh id seeds enabled.
fn plan_record(
    existing: &[StoredUpstreamKey],
    id: KeyId,
    secret: &str,
    now: u64,
) -> StoredUpstreamKey {
    match existing.iter().find(|key| key.id() == &id) {
        // Re-seeding refreshes key material only: provider, config, and
        // operator-managed fields of the stored record carry over, or every
        // console restart would silently wipe them.
        Some(current) => StoredUpstreamKey::new(
            id,
            UpstreamKeySecret::new(secret.to_owned()),
            current.enabled(),
            current.created_at_unix(),
        )
        .with_provider(current.provider().to_owned())
        .with_config_json(current.config_json().map(str::to_owned))
        .with_free_models_enabled(current.free_models_enabled())
        .with_trace_enabled(current.trace_enabled())
        .with_last_enabled_at_unix(current.last_enabled_at_unix())
        .with_disable_cause(current.disable_cause()),
        None => StoredUpstreamKey::new(id, UpstreamKeySecret::new(secret.to_owned()), true, now),
    }
}

fn seeding_failed() -> AppError {
    AppError::Adapter("upstream key seeding failed")
}
