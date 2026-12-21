#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod eligibility;
mod machine;
mod types;

pub use eligibility::{catalog_permits, status_eligible};
pub use machine::{KeyPool, METER_STALENESS_SECS};
pub use types::{
    AvailabilitySnapshot, DisableReason, FailureKind, KeyId, KeyLifecycle, KeyPoolError,
    KeySelection, KeyStatus, MeterPolicy, MeterSnapshot, MeterStatus, SessionId, UpstreamMeters,
};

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
/// Maximum sticky-session mappings held at once.
///
/// Insertion beyond this bound first sweeps expired mappings, then evicts the
/// stalest mapping, so distinct-session floods cannot grow memory without
/// limit. Named bound per `.rules/engineering.md`; the spec carries no number
/// (`TBD` there), this is the proxy-chosen bound.
pub const MAX_STICKY_SESSIONS: usize = 65_536;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_runtime;
