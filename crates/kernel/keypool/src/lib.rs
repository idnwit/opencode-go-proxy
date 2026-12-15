#![doc = include_str!("../README.md")]

/// Unix timestamp in seconds, supplied explicitly to keep the state machine deterministic.
pub type UnixSeconds = u64;
/// Cooldown after an upstream rate-limit response.
pub const RATE_LIMIT_COOLDOWN_SECS: u64 = 300;
/// Cooldown after an upstream server or network failure.
pub const FAILURE_COOLDOWN_SECS: u64 = 60;
/// Sticky-session idle time to live.
pub const STICKY_SESSION_TTL_SECS: u64 = 3600;
/// Maximum upstream keys tried for one request.
pub const MAX_FAILOVER_ATTEMPTS: usize = 3;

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

/// One upstream quota meter observation.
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

/// Rolling, weekly, and monthly upstream meter observations.
pub struct UpstreamMeters {
    rolling: Option<MeterSnapshot>,
    weekly: Option<MeterSnapshot>,
    monthly: Option<MeterSnapshot>,
}

impl UpstreamMeters {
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
pub struct KeySelection {
    key_id: KeyId,
    failover: bool,
}

impl KeySelection {
    /// Creates a selection fact.
    pub fn new(key_id: KeyId, failover: bool) -> Self {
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
pub struct KeyStatus {
    key_id: KeyId,
    lifecycle: KeyLifecycle,
    sticky_sessions: usize,
    meters: UpstreamMeters,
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
        }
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
}

/// Key-pool state machine errors.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeyPoolError {
    /// No key is eligible after applying state, meter, and failover rules.
    PoolExhausted,
    /// The named key is not configured.
    UnknownKey,
}

impl KeyPoolError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::PoolExhausted => "pool_exhausted",
            Self::UnknownKey => "unknown_upstream_key",
        }
    }
}

/// Pure sticky-session round-robin key-pool state machine.
pub struct KeyPool {
    keys: Vec<KeyId>,
    cursor: usize,
}

impl KeyPool {
    /// Creates a pool whose configured keys start active.
    pub fn new(keys: Vec<KeyId>) -> Self {
        Self { keys, cursor: 0 }
    }

    /// Returns the number of configured keys.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// Returns whether no keys are configured.
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Returns the current round-robin cursor position.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Selects or reuses a key for one session at the supplied time.
    pub fn select(
        &mut self,
        session: &SessionId,
        now: UnixSeconds,
    ) -> Result<KeySelection, KeyPoolError> {
        let _ = (session, now);
        todo!()
    }

    /// Moves a session after a pre-first-byte failure and selects another eligible key.
    pub fn failover(
        &mut self,
        session: &SessionId,
        failed_key: &KeyId,
        failure: FailureKind,
        now: UnixSeconds,
    ) -> Result<KeySelection, KeyPoolError> {
        let _ = (session, failed_key, failure, now);
        todo!()
    }

    /// Records upstream meter observations for one key.
    pub fn update_meters(
        &mut self,
        key: &KeyId,
        meters: UpstreamMeters,
        now: UnixSeconds,
    ) -> Result<(), KeyPoolError> {
        let _ = (key, meters, now);
        todo!()
    }

    /// Sets operator-controlled enablement for one key.
    pub fn set_enabled(&mut self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError> {
        let _ = (key, enabled);
        todo!()
    }

    /// Returns operator-visible status for one key.
    pub fn status(&self, key: &KeyId, now: UnixSeconds) -> Result<KeyStatus, KeyPoolError> {
        let _ = (key, now);
        todo!()
    }
}
