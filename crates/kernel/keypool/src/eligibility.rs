//! Pure eligibility rules shared by runtime key selection and console views.
//!
//! One predicate answers "can this key take traffic now", so an operator pill
//! and the proxy's selection can never disagree about lifecycle, meter, or
//! free-model fallback state. Catalog membership is shared the same way: an
//! unknown catalog never excludes, a known one excludes ids it no longer lists.

use std::collections::BTreeSet;

use crate::{
    KeyLifecycle, KeyStatus, MeterPolicy, MeterSnapshot, MeterStatus, UnixSeconds, UpstreamMeters,
};

/// Whether one meter observation currently reports rate limiting.
fn meter_rate_limited(snapshot: Option<&MeterSnapshot>, now: UnixSeconds) -> bool {
    match snapshot {
        Some(snapshot) => {
            snapshot.status() == MeterStatus::RateLimited
                && now.saturating_sub(snapshot.observed_at_unix()) < crate::METER_STALENESS_SECS
        }
        None => false,
    }
}

/// Whether one key can take traffic under `policy` at `now`.
///
/// `Strict` requires an active lifecycle, no fresh unavailable availability
/// signal, and no fresh rate-limited rolling or monthly meter.
/// `AllowRateLimitedFallback` is the free-model fallback: the key must be
/// active, free of a fresh unavailable signal, and free-model enabled.
pub(crate) fn key_eligible(
    lifecycle: KeyLifecycle,
    meters: &UpstreamMeters,
    free_models_enabled: bool,
    policy: MeterPolicy,
    now: UnixSeconds,
) -> bool {
    if lifecycle != KeyLifecycle::Active || meters.unavailable(now) {
        return false;
    }
    match policy {
        MeterPolicy::Strict => {
            !meter_rate_limited(meters.rolling(), now) && !meter_rate_limited(meters.monthly(), now)
        }
        MeterPolicy::AllowRateLimitedFallback => free_models_enabled,
    }
}

/// [`key_eligible`] over an operator-visible status snapshot.
pub fn status_eligible(status: &KeyStatus, policy: MeterPolicy, now: UnixSeconds) -> bool {
    key_eligible(
        status.lifecycle(),
        status.meters(),
        status.free_models_enabled(),
        policy,
        now,
    )
}

/// Whether a last-known catalog permits `model`.
///
/// `None` means the catalog is unknown and never excludes; a known catalog
/// excludes every id it does not list.
pub fn catalog_permits(known_models: Option<&BTreeSet<String>>, model: &str) -> bool {
    match known_models {
        None => true,
        Some(models) => models.contains(model),
    }
}
