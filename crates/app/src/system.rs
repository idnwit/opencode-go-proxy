//! Process-time and operating-system randomness adapters.
//!
//! Feature services remain deterministic by injection; this module is the one
//! composition-root place that reads the system clock or OS randomness.

use std::time::{SystemTime, UNIX_EPOCH};

/// Returns current Unix time in milliseconds, or zero before the epoch.
pub(crate) fn now_unix_millis() -> u64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => u64::try_from(duration.as_millis()).unwrap_or(u64::MAX),
        Err(_) => 0,
    }
}

/// Returns current Unix time in seconds, or zero before the epoch.
pub(crate) fn now_unix_seconds() -> u64 {
    now_unix_millis() / 1_000
}

/// Reads cryptographically secure bytes from the operating system.
///
/// Token generation cannot fail open with predictable bytes. OS randomness is
/// therefore retried briefly and the process aborts if the platform cannot
/// provide it at all; that is a platform invariant violation, not input data.
pub(crate) fn secure_random_bytes() -> [u8; 32] {
    let mut bytes = [0_u8; 32];
    for _ in 0..3 {
        if getrandom::getrandom(&mut bytes).is_ok() {
            return bytes;
        }
    }
    tracing::error!("operating-system secure randomness unavailable; aborting");
    std::process::abort()
}

/// Encodes bytes as lowercase hexadecimal without pulling in a hex crate.
pub(crate) fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}
