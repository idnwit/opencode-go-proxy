//! Value types for the key-pool state machine. Invariant types have private
//! fields and validated constructors; nothing here performs I/O.

use crate::UnixSeconds;

/// An opaque upstream key identifier; never key material.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct KeyId {
    value: String,
}

impl KeyId {
    /// Creates an opaque key identifier.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// Returns the opaque id.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

/// An opaque upstream session identifier.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct SessionId {
    value: String,
}

impl SessionId {
    /// Creates an opaque session identifier.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
        }
    }

    /// Returns the opaque id.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

/// Operator-visible lifecycle state of one upstream key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyLifecycle {
    /// Eligible for new sessions.
    Active,
    /// Temporarily ineligible after a failure.
    Cooldown,
    /// Ineligible until an operator enables it.
    Disabled,
}

/// Health of one upstream quota meter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MeterStatus {
    /// The meter accepts traffic.
    Ok,
    /// The meter is rate-limited.
    RateLimited,
}

/// How key selection treats fresh upstream `rate-limited` meters.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MeterPolicy {
    /// Skips keys whose fresh rolling or monthly meter reports `rate-limited`.
    #[default]
    Strict,
    /// Prefers non-rate-limited `Active` keys first, falling back to `Active`
    /// keys whose meters report `rate-limited` when no non-rate-limited key is
    /// available (still excluding `Disabled` and `Cooldown` keys).
    AllowRateLimitedFallback,
}

/// One upstream quota meter observation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MeterSnapshot {
    status: MeterStatus,
    percent: u8,
    resets_at_unix: u64,
    observed_at_unix: u64,
}

impl MeterSnapshot {
    /// Creates one meter observation.
    pub fn new(
        status: MeterStatus,
        percent: u8,
        resets_at_unix: u64,
        observed_at_unix: u64,
    ) -> Self {
        Self {
            status,
            percent,
            resets_at_unix,
            observed_at_unix,
        }
    }

    /// Returns the meter health.
    pub fn status(&self) -> MeterStatus {
        self.status
    }
    /// Returns the upstream-reported percentage.
    pub fn percent(&self) -> u8 {
        self.percent
    }
    /// Returns the meter reset instant.
    pub fn resets_at_unix(&self) -> u64 {
        self.resets_at_unix
    }
    /// Returns when the proxy observed the meter.
    pub fn observed_at_unix(&self) -> u64 {
        self.observed_at_unix
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AvailabilitySnapshot {
    pub available: bool,
    pub observed_at_unix: u64,
    pub balances: Vec<(String, String)>,
}

/// Rolling, weekly, and monthly upstream meter observations.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpstreamMeters {
    rolling: Option<MeterSnapshot>,
    weekly: Option<MeterSnapshot>,
    monthly: Option<MeterSnapshot>,
    availability: Option<AvailabilitySnapshot>,
}

impl UpstreamMeters {
    pub fn with_availability(mut self, availability: Option<AvailabilitySnapshot>) -> Self {
        self.availability = availability;
        self
    }

    pub fn availability(&self) -> Option<&AvailabilitySnapshot> {
        self.availability.as_ref()
    }

    pub(crate) fn unavailable(&self, now: u64) -> bool {
        self.availability.as_ref().is_some_and(|snapshot| {
            !snapshot.available
                && now.saturating_sub(snapshot.observed_at_unix) < crate::METER_STALENESS_SECS
        })
    }

    /// Creates a meter set; absent meters are unknown.
    pub fn new(
        rolling: Option<MeterSnapshot>,
        weekly: Option<MeterSnapshot>,
        monthly: Option<MeterSnapshot>,
    ) -> Self {
        Self {
            rolling,
            weekly,
            monthly,
            availability: None,
        }
    }

    /// Returns the rolling meter.
    pub fn rolling(&self) -> Option<&MeterSnapshot> {
        self.rolling.as_ref()
    }
    /// Returns the weekly meter.
    pub fn weekly(&self) -> Option<&MeterSnapshot> {
        self.weekly.as_ref()
    }
    /// Returns the monthly meter.
    pub fn monthly(&self) -> Option<&MeterSnapshot> {
        self.monthly.as_ref()
    }
}

/// Why a key is operator-ineligible.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DisableReason {
    /// An operator disabled the key.
    Manual,
    /// Upstream rejected the credential itself (401 or 403).
    InvalidCredential,
}

/// Why an upstream attempt failed before the first response byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureKind {
    /// Upstream returned 429.
    RateLimited,
    /// Upstream returned a 5xx response.
    ServerError,
    /// The connection or transport failed.
    Network,
    /// Upstream rejected the credential with 401 or 403.
    InvalidCredential,
}

/// The key selected for one session.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeySelection {
    key_id: KeyId,
    failover: bool,
}

impl KeySelection {
    /// Creates a selection fact.
    pub(crate) fn new(key_id: KeyId, failover: bool) -> Self {
        Self { key_id, failover }
    }

    /// Returns the selected key.
    pub fn key_id(&self) -> &KeyId {
        &self.key_id
    }
    /// Returns whether this selection moved the session after a failure.
    pub fn failover(&self) -> bool {
        self.failover
    }
}

/// Operator-visible status of one upstream key.
#[derive(Clone, Debug)]
pub struct KeyStatus {
    key_id: KeyId,
    lifecycle: KeyLifecycle,
    sticky_sessions: usize,
    meters: UpstreamMeters,
    cooldown_until_unix: Option<UnixSeconds>,
    disabled_reason: Option<DisableReason>,
    invalid_credential_observed_at_unix: Option<UnixSeconds>,
    free_models_enabled: bool,
}

impl KeyStatus {
    /// Creates one key status snapshot.
    pub fn new(
        key_id: KeyId,
        lifecycle: KeyLifecycle,
        sticky_sessions: usize,
        meters: UpstreamMeters,
    ) -> Self {
        Self {
            key_id,
            lifecycle,
            sticky_sessions,
            meters,
            cooldown_until_unix: None,
            disabled_reason: None,
            invalid_credential_observed_at_unix: None,
            free_models_enabled: true,
        }
    }

    /// Attaches the cooldown expiry instant when the key is cooling.
    pub fn with_cooldown_until(mut self, until: Option<UnixSeconds>) -> Self {
        self.cooldown_until_unix = until;
        self
    }

    /// Attaches the disable reason when the key is disabled.
    pub fn with_disabled_reason(mut self, reason: Option<DisableReason>) -> Self {
        self.disabled_reason = reason;
        self
    }

    /// Attaches when the invalid-credential failure was observed.
    pub fn with_invalid_credential_observed_at(mut self, instant: Option<UnixSeconds>) -> Self {
        self.invalid_credential_observed_at_unix = instant;
        self
    }

    /// Attaches whether the key is eligible for free-model fallback selection.
    pub fn with_free_models_enabled(mut self, enabled: bool) -> Self {
        self.free_models_enabled = enabled;
        self
    }

    /// Returns the cooldown expiry instant when the key is cooling.
    pub fn cooldown_until_unix(&self) -> Option<UnixSeconds> {
        self.cooldown_until_unix
    }

    /// Returns why the key is disabled, when it is.
    pub fn disabled_reason(&self) -> Option<DisableReason> {
        self.disabled_reason
    }

    /// Returns when the invalid-credential failure was observed, when the
    /// key is disabled for that cause.
    pub fn invalid_credential_observed_at_unix(&self) -> Option<UnixSeconds> {
        self.invalid_credential_observed_at_unix
    }

    /// Returns the key id.
    pub fn key_id(&self) -> &KeyId {
        &self.key_id
    }
    /// Returns the lifecycle state.
    pub fn lifecycle(&self) -> KeyLifecycle {
        self.lifecycle
    }
    /// Returns the number of live sticky mappings.
    pub fn sticky_sessions(&self) -> usize {
        self.sticky_sessions
    }
    /// Returns the latest upstream meters.
    pub fn meters(&self) -> &UpstreamMeters {
        &self.meters
    }
    /// Returns whether the key is eligible for free-model fallback selection.
    pub fn free_models_enabled(&self) -> bool {
        self.free_models_enabled
    }
}

/// Key-pool state machine errors.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeyPoolError {
    /// No key is eligible after applying state, meter, and failover rules.
    PoolExhausted,
    /// The named key is not configured.
    UnknownKey,
    /// The key is already configured in the pool.
    DuplicateKey,
}

impl KeyPoolError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::PoolExhausted => "pool_exhausted",
            Self::UnknownKey => "unknown_upstream_key",
            Self::DuplicateKey => "duplicate_upstream_key",
        }
    }
}

impl core::fmt::Display for KeyPoolError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for KeyPoolError {}

/// Internal lifecycle with the data needed to compute time-based transitions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum KeyState {
    Active,
    Cooldown {
        until: UnixSeconds,
    },
    Disabled {
        reason: DisableReason,
        invalid_observed_at: Option<UnixSeconds>,
    },
}

impl KeyState {
    /// The operator-visible lifecycle at the supplied instant. Cooldown expiry
    /// is a pure function of time, so no mutation is ever needed to expire.
    pub(crate) fn at(self, now: UnixSeconds) -> KeyLifecycle {
        match self {
            Self::Active => KeyLifecycle::Active,
            Self::Cooldown { until } => {
                if now >= until {
                    KeyLifecycle::Active
                } else {
                    KeyLifecycle::Cooldown
                }
            }
            Self::Disabled { .. } => KeyLifecycle::Disabled,
        }
    }
}
