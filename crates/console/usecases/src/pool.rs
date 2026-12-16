//! Key-pool console assembly: runtime state joined with stored key metadata
//! and upstream meter polls, per `docs/specs/console/06-key-pool.md`.
//!
//! Meters come from the upstream `/v1/usage` endpoint, polled on page load
//! through a short cache — never one upstream call per row per view without
//! bound (rule 5). Poll failures and absent meters render as `—`, never as
//! zero, and never block pool management actions (invariant).

use std::collections::HashMap;

use ocp_kernel_keypool::{
    DisableReason, KeyId, KeyLifecycle, KeyPoolError, KeyStatus, MeterSnapshot, MeterStatus,
    UnixSeconds, UpstreamMeters,
};
use ocp_storage_contract::KeyPoolStore;
use ocp_upstream_contract::UpstreamClient;

use crate::ConsoleError;
pub use crate::pool_meters::MeterCache;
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
    /// Adds one key to the live pool in the active state.
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError>;
    /// Pushes one polled meter snapshot into the live pool so selection
    /// skips rate-limited keys (`docs/specs/core/02-key-pool.md` quota
    /// awareness rule 2).
    fn update_meters(&self, key: &KeyId, meters: UpstreamMeters);
    /// Whether the statuses are last-known pool-sync reports rather than
    /// the live pool.
    ///
    /// Split-mode account services answer `true`: mutations persist to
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
    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
    fn update_meters(&self, _key: &KeyId, _meters: UpstreamMeters) {}
}

/// One rendered pool row: metadata, runtime state, and latest meters.
pub struct PoolKeyRow {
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
/// the same boundary rule as the machine admin API
/// (`crates/edge/admin/src/generate.rs`); duplicated here because console
/// use cases must not depend on the edge layer.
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
    let statuses = pool.statuses(now);

    // On-load meter refresh: keys that are not disabled and whose cache
    // entry is absent or older than the TTL. Disabled keys keep whatever
    // the last successful poll saw — the credential may be invalid, so
    // polling it again buys nothing.
    let state_by_id: HashMap<KeyId, KeyStatus> = statuses
        .iter()
        .map(|s| (s.key_id().clone(), s.clone()))
        .collect();
    let to_fetch: Vec<(KeyId, String)> = records
        .iter()
        .filter(|record| {
            let cooling_or_active = state_by_id
                .get(record.id())
                .is_some_and(|s| s.lifecycle() != KeyLifecycle::Disabled);
            cooling_or_active && !cache.fresh(record.id(), now)
        })
        .map(|record| (record.id().clone(), record.secret().expose().to_owned()))
        .collect();
    for (id, meters) in poll_meters(upstream, &to_fetch, now).await {
        cache.insert(id.clone(), meters.clone(), now);
        // Quota awareness (`docs/specs/core/02-key-pool.md` rule 2): the
        // same successful poll feeds the selecting pool, so a rate-limited
        // meter skips the key for new sessions within this page load.
        // Failed polls yield no entry — existing pool meters stay in place
        // and age out through the 600-second staleness rule.
        pool.update_meters(&id, meters);
    }

    let mut rows = Vec::new();
    for status in &statuses {
        let Some(record) = records.iter().find(|r| r.id() == status.key_id()) else {
            continue;
        };
        // Meter source precedence: the console's own latest-successful poll
        // cache first; otherwise the snapshots the status itself carries.
        // For a live pool those are the same polls pushed back through
        // `update_meters`; for a last-known registry they are the proxy's
        // latest sync report (`docs/specs/console/06-key-pool.md` rule 4).
        let meters = cache
            .get(status.key_id())
            .or_else(|| Some(status.meters().clone()))
            .filter(|m| m.rolling().is_some() || m.weekly().is_some() || m.monthly().is_some());
        let rolling = meters.as_ref().and_then(|m| m.rolling().cloned());
        let weekly = meters.as_ref().and_then(|m| m.weekly().cloned());
        let monthly = meters.as_ref().and_then(|m| m.monthly().cloned());
        let rate_limited_skip = status.lifecycle() == KeyLifecycle::Active
            && [rolling.as_ref(), monthly.as_ref()]
                .into_iter()
                .flatten()
                .any(|m| m.status() == MeterStatus::RateLimited);
        rows.push(PoolKeyRow {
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
        });
    }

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
        last_known: pool.last_known(),
    })
}
