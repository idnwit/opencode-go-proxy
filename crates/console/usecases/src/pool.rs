//! Key-pool console assembly: runtime state joined with stored key metadata
//! and upstream meter polls, per `docs/specs/console/06-key-pool.md`.
//!
//! Meters come from the upstream `/v1/usage` endpoint, polled on page load
//! through a short cache — never one upstream call per row per view without
//! bound (rule 5). Poll failures and absent meters render as `—`, never as
//! zero, and never block pool management actions (invariant).

use std::collections::{HashMap, HashSet};

use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, METER_STALENESS_SECS,
    MeterSnapshot, MeterStatus, UnixSeconds, UpstreamMeters,
};
use ocp_storage_contract::{AliasDefinition, KeyPoolStore, StoredUpstreamKey};
use ocp_upstream_contract::{PricedModel, UpstreamClient};

use crate::ConsoleError;
pub(crate) use crate::pool_meters::MeterCache;
use crate::pool_meters::poll_meters;

/// Meter cache TTL in seconds: `docs/specs/console/06-key-pool.md` rule 5
/// ("leaning 60 s" — the page-load poll strategy chosen there).
pub const METER_CACHE_TTL_SECS: u64 = 60;

/// Bounded meter-fetch concurrency: chunks of this many keys poll in
/// parallel, so a large pool never opens unbounded upstream connections.
pub const METER_FETCH_CONCURRENCY: usize = 4;

/// Runtime key-pool port declared by the console feature.
///
/// The forwarding path owns the live pool; the composition root wires a
/// handle to that owner in here. The console never touches forwarding
/// internals directly.
pub trait PoolRuntime: Send + Sync {
    /// Returns operator-visible status for every key at `now`.
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus>;
    /// Applies operator enablement to the live pool.
    ///
    /// Failures propagate: a mutation the live pool rejects must surface to
    /// the operator rather than pretend the invariant holds.
    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError>;
    /// Applies the operator `free_models_enabled` toggle to the live pool.
    fn set_free_models_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError>;
    /// Adds one key to the live pool in the active state.
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError>;
    /// Removes one key from the live pool.
    fn remove_key(&self, key: &KeyId) -> Result<(), KeyPoolError>;
    /// Records an operator request to refresh one key's upstream meter now
    /// (`docs/specs/core/06-account-service.md` refresh-on-demand). The
    /// request rides the next pool-sync round; delivery is at-most-once by
    /// design. Default is a no-op for runtimes without a refresh channel.
    fn request_meter_refresh(&self, _key: &KeyId) {}

    /// Returns the latest priced-model catalog entries reported for one
    /// key: display data for the key detail screen
    /// (`docs/specs/core/08-provider-routing.md` priced-model catalog). The
    /// default is empty — a runtime without catalog reporting displays
    /// nothing rather than inventing data.
    fn priced_models(&self, _key: &KeyId) -> Vec<PricedModel> {
        Vec::new()
    }

    /// Pushes one polled meter snapshot into the live pool so selection
    /// skips rate-limited keys (`docs/specs/core/02-key-pool.md` quota
    /// awareness rule 2).
    fn update_meters(&self, key: &KeyId, meters: UpstreamMeters);

    /// Returns the provider's last-known free-model ids.
    ///
    /// Alias availability uses the same free-model fallback as key selection:
    /// a rate-limited key may still serve a free model. The set is keyed by
    /// provider because a model id free under one provider may be paid under
    /// another. The default is empty, so an unknown set falls back to strict
    /// meter policy rather than over-reporting availability.
    fn free_models(&self, _provider: &str) -> HashSet<String> {
        HashSet::new()
    }

    /// Installs the servable alias definitions into a live local routing
    /// table.
    ///
    /// The single-process dev/test composition wires a real router here so
    /// console edits take effect without a sync loop. The two-service console
    /// leaves the default no-op: aliases reach the proxy through pool sync.
    fn sync_aliases(&self, _aliases: Vec<AliasDefinition>) {}
    /// Whether the statuses are last-known pool-sync reports rather than
    /// the live pool.
    ///
    /// The combined console service answers `true`: mutations persist to
    /// storage immediately but reach the proxy's runtime pool on the next
    /// sync round, and rendered meters are the proxy's reported snapshots.
    /// The live-pool wiring answers `false` — mutations apply in-process.
    fn last_known(&self) -> bool {
        false
    }
}

/// A pool runtime for tests and bootstrap wiring without a live forwarder.
pub struct NullPoolRuntime;

impl PoolRuntime for NullPoolRuntime {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        Vec::new()
    }
    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn set_free_models_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn remove_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {}
}

/// One rendered pool row: metadata, runtime state, and latest meters.
pub struct PoolKeyRow {
    pub provider: String,
    pub availability: Option<ocp_kernel_keypool::AvailabilitySnapshot>,
    pub supports_balance: bool,
    /// Opaque key id used in action URLs; never key material.
    pub key_id: KeyId,
    /// Masked display form: `oc_sk_` prefix, body fragment, last four.
    pub masked: String,
    /// Creation time in unix seconds.
    pub added_at_unix: u64,
    /// Runtime lifecycle at render time.
    pub lifecycle: KeyLifecycle,
    /// Remaining cooldown seconds when cooling.
    pub cooldown_remaining_secs: Option<u64>,
    /// Why the key is disabled, when it is.
    pub disabled_reason: Option<DisableReason>,
    /// Live sticky-session count.
    pub sticky_sessions: usize,
    /// Rolling 5h meter, when observed.
    pub rolling: Option<MeterSnapshot>,
    /// Weekly meter, when observed.
    pub weekly: Option<MeterSnapshot>,
    /// Monthly meter, when observed.
    pub monthly: Option<MeterSnapshot>,
    /// Whether selection currently skips this key for rate-limited meters.
    pub rate_limited_skip: bool,
    /// Whether this key accepts free-model traffic.
    pub free_models_enabled: bool,
    /// Whether request-body tracing is enabled for this key.
    pub trace_enabled: bool,
}

/// The assembled `/admin/pool` view.
pub struct AdminPoolView {
    /// One row per pool key in pool order.
    pub rows: Vec<PoolKeyRow>,
    /// Active key count.
    pub active: usize,
    /// Cooldown key count.
    pub cooldown: usize,
    /// Disabled key count.
    pub disabled: usize,
    /// Total key count.
    pub total: usize,
    /// Total live sticky sessions across keys.
    pub sticky_total: usize,
    /// Seconds until the earliest cooldown expiry, when any key cools.
    pub next_cooldown_in_secs: Option<u64>,
    /// Keys disabled for invalid credentials.
    pub invalid_credential: usize,
    /// Keys disabled manually.
    pub manual: usize,
    /// Whether the view renders last-known sync state: mutations apply to
    /// the proxy on the next sync round rather than in-process.
    pub last_known: bool,
}

/// The masked display form: `oc_sk_` prefix plus the body's first and last
/// fragments. The only key-material-derived string that may ever render
/// (`docs/specs/console/06-key-pool.md` invariant — never the full key).
pub fn mask_upstream_key(secret: &str) -> String {
    if let Some(body) = secret.strip_prefix("sk-") {
        let tail: String = body
            .chars()
            .rev()
            .take(4)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        return if body.chars().count() >= 8 {
            format!("sk-…{tail}")
        } else {
            "sk-…".to_owned()
        };
    }
    let Some(body) = secret.strip_prefix("oc_sk_") else {
        return "oc_sk_…".to_owned();
    };
    let len = body.len();
    if len >= 8 {
        format!("oc_sk_{}…{}", &body[..4], &body[len - 4..])
    } else if len >= 4 {
        format!("oc_sk_…{}", &body[len - 4..])
    } else {
        "oc_sk_…".to_owned()
    }
}

/// `oc_sk_` plus an alphanumeric/`-`/`_` body of at least 16 characters —
/// the shared upstream-key boundary rule enforced at the storage write.
pub(crate) fn valid_upstream_key_shape(value: &str) -> bool {
    let Some(body) = value.strip_prefix("oc_sk_") else {
        return false;
    };
    body.len() >= 16
        && body
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Assembles the pool page view: stored key metadata joined with runtime
/// state, meters merged from the cache and bounded on-load polls.
pub(crate) async fn assemble<S, U>(
    storage: &S,
    upstream: &U,
    pool: &dyn PoolRuntime,
    cache: &MeterCache,
    now: UnixSeconds,
) -> Result<AdminPoolView, ConsoleError>
where
    S: KeyPoolStore,
    U: UpstreamClient,
{
    let records = storage
        .list_upstream_keys()
        .await
        .map_err(|_| ConsoleError::Backend)?;
    let runtime_by_id: HashMap<KeyId, KeyStatus> = pool
        .statuses(now)
        .into_iter()
        .map(|status| (status.key_id().clone(), status))
        .collect();
    let last_known = pool.last_known();
    let statuses: Vec<KeyStatus> = records
        .iter()
        .map(|record| effective_status(record, runtime_by_id.get(record.id()), now, last_known))
        .collect();
    refresh_meters(upstream, &records, &statuses, pool, cache, now, last_known).await;

    let rows: Vec<PoolKeyRow> = statuses
        .iter()
        .zip(records.iter())
        .map(|(status, record)| build_row(status, record, cache, now))
        .collect();

    let count = |lifecycle| rows.iter().filter(|row| row.lifecycle == lifecycle).count();
    let next_cooldown_in_secs = rows
        .iter()
        .filter_map(|row| row.cooldown_remaining_secs)
        .min();
    Ok(AdminPoolView {
        total: rows.len(),
        active: count(KeyLifecycle::Active),
        cooldown: count(KeyLifecycle::Cooldown),
        disabled: count(KeyLifecycle::Disabled),
        sticky_total: rows.iter().map(|row| row.sticky_sessions).sum(),
        next_cooldown_in_secs,
        invalid_credential: rows
            .iter()
            .filter(|row| row.disabled_reason == Some(DisableReason::InvalidCredential))
            .count(),
        manual: rows
            .iter()
            .filter(|row| row.disabled_reason == Some(DisableReason::Manual))
            .count(),
        rows,
        last_known,
    })
}

/// On-load meter refresh: keys that are not disabled and whose cache entry
/// is absent or older than the TTL. Disabled keys keep whatever the last
/// successful poll saw — the credential may be invalid, so polling it again
/// buys nothing. A last-known registry never polls upstream: meters arrive
/// through the proxy's sync reports.
async fn refresh_meters<U: UpstreamClient>(
    upstream: &U,
    records: &[StoredUpstreamKey],
    statuses: &[KeyStatus],
    pool: &dyn PoolRuntime,
    cache: &MeterCache,
    now: UnixSeconds,
    last_known: bool,
) {
    let to_fetch: Vec<(KeyId, String)> = if last_known {
        Vec::new()
    } else {
        records
            .iter()
            .zip(statuses)
            .filter(|(record, status)| {
                status.lifecycle() != KeyLifecycle::Disabled && !cache.fresh(record.id(), now)
            })
            .map(|(record, _)| (record.id().clone(), record.secret().expose().to_owned()))
            .collect()
    };
    for (id, meters) in poll_meters(upstream, &to_fetch, now).await {
        cache.insert(id.clone(), meters.clone(), now);
        // Quota awareness (`docs/specs/core/02-key-pool.md` rule 2): the
        // same successful poll feeds the selecting pool, so a rate-limited
        // meter skips the key for new sessions within this page load.
        // Failed polls yield no entry — existing pool meters stay in place
        // and age out through the 600-second staleness rule.
        pool.update_meters(&id, meters);
    }
}

/// Builds one rendered pool row from its joined status and stored metadata.
fn build_row(
    status: &KeyStatus,
    record: &StoredUpstreamKey,
    cache: &MeterCache,
    now: UnixSeconds,
) -> PoolKeyRow {
    // Meter source precedence: the console's own latest-successful poll cache
    // first; otherwise the snapshots the status itself carries. For a live
    // pool those are the same polls pushed back through `update_meters`; for
    // a last-known registry they are the proxy's latest sync report
    // (`docs/specs/console/06-key-pool.md` rule 4).
    let meters = cache
        .get(status.key_id())
        .or_else(|| Some(status.meters().clone()))
        .map(|m| fresh_meters(&m, now))
        .filter(|m| m.rolling().is_some() || m.weekly().is_some() || m.monthly().is_some());
    let rolling = meters.as_ref().and_then(|m| m.rolling().cloned());
    let weekly = meters.as_ref().and_then(|m| m.weekly().cloned());
    let monthly = meters.as_ref().and_then(|m| m.monthly().cloned());
    let rate_limited_skip = status.lifecycle() == KeyLifecycle::Active
        && [rolling.as_ref(), monthly.as_ref()]
            .into_iter()
            .flatten()
            .any(|m| m.status() == MeterStatus::RateLimited);
    PoolKeyRow {
        provider: record.provider().to_owned(),
        availability: status.meters().availability().cloned(),
        supports_balance: false,
        key_id: status.key_id().clone(),
        masked: mask_upstream_key(record.secret().expose()),
        added_at_unix: record.created_at_unix(),
        lifecycle: status.lifecycle(),
        cooldown_remaining_secs: status
            .cooldown_until_unix()
            .map(|until| until.saturating_sub(now)),
        disabled_reason: status.disabled_reason(),
        sticky_sessions: status.sticky_sessions(),
        rolling,
        weekly,
        monthly,
        rate_limited_skip,
        free_models_enabled: record.free_models_enabled(),
        trace_enabled: record.trace_enabled(),
    }
}

/// Drops snapshots older than the kernel staleness window
/// (`docs/specs/core/02-key-pool.md` rule 3): rendering uses the same
/// 600-second cutoff as key selection, so stale meters show as absent rather
/// than permanent percentages or rate-limited pills.
fn fresh_meters(meters: &UpstreamMeters, now: UnixSeconds) -> UpstreamMeters {
    fn keep(snapshot: Option<&MeterSnapshot>, now: UnixSeconds) -> Option<MeterSnapshot> {
        snapshot
            .filter(|snap| now.saturating_sub(snap.observed_at_unix()) < METER_STALENESS_SECS)
            .cloned()
    }
    UpstreamMeters::new(
        keep(meters.rolling(), now),
        keep(meters.weekly(), now),
        keep(meters.monthly(), now),
    )
    .with_availability(meters.availability().cloned())
}

/// Joins one stored key with its runtime status.
///
/// Stored records are authoritative for which keys exist and whether the
/// operator has them enabled. A live pool supplies the full runtime state;
/// a last-known registry (the combined console service) supplies only
/// runtime observations — sticky sessions, cooldown, meters — while stored
/// enablement and disable causes render immediately after a mutation,
/// before the next proxy sync round reports back.
pub(crate) fn effective_status(
    record: &StoredUpstreamKey,
    runtime: Option<&KeyStatus>,
    now: UnixSeconds,
    last_known: bool,
) -> KeyStatus {
    if !last_known && let Some(status) = runtime {
        return status.clone();
    }
    let sticky = runtime.map_or(0, KeyStatus::sticky_sessions);
    let meters = runtime.map_or_else(
        || UpstreamMeters::new(None, None, None),
        |status| status.meters().clone(),
    );
    if !record.enabled() {
        let reason = record
            .disable_cause()
            .or_else(|| runtime.and_then(KeyStatus::disabled_reason))
            .or(Some(DisableReason::Manual));
        return KeyStatus::new(record.id().clone(), KeyLifecycle::Disabled, sticky, meters)
            .with_disabled_reason(reason)
            .with_invalid_credential_observed_at(
                runtime.and_then(KeyStatus::invalid_credential_observed_at_unix),
            );
    }
    let cooldown_until = runtime
        .and_then(KeyStatus::cooldown_until_unix)
        .filter(|until| *until > now);
    let lifecycle = if cooldown_until.is_some() {
        KeyLifecycle::Cooldown
    } else {
        KeyLifecycle::Active
    };
    KeyStatus::new(record.id().clone(), lifecycle, sticky, meters)
        .with_cooldown_until(cooldown_until)
}
