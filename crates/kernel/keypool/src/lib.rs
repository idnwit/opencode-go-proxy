#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod machine;
mod types;

pub use machine::{KeyPool, METER_STALENESS_SECS};
pub use types::{
    FailureKind, KeyId, KeyLifecycle, KeyPoolError, KeySelection, KeyStatus, MeterSnapshot,
    MeterStatus, SessionId, UpstreamMeters,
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

#[cfg(test)]
mod tests;
