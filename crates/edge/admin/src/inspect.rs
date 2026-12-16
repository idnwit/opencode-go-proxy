//! Runtime key-pool inspection port.
//!
//! Pool status (`docs/specs/core/05-admin-api.md`) requires runtime state —
//! sticky-session counts and upstream meters — that persistence never holds.
//! The forwarding path owns the key-pool state machine, so the admin service
//! reads it through this port rather than touching shared state directly.
//!
//! The port is synchronous and object-safe: the kernel key pool is a pure
//! in-memory state machine, so a production implementation is a handle that
//! snapshots or messages the pool owner. Wiring that handle is the
//! composition root's job.

use ocp_kernel_keypool::{KeyId, KeyPoolError, KeyStatus, UnixSeconds};

/// Runtime key-pool inspection and operator control port.
pub trait PoolInspector: Send + Sync {
    /// Returns operator-visible status for every configured key at `now`.
    fn statuses(&self, now: UnixSeconds) -> Vec<KeyStatus>;

    /// Propagates operator enablement to the runtime pool.
    ///
    /// Persistence remains the source of truth across restarts; this call
    /// applies the change to the live pool so traffic stops or resumes
    /// without waiting for a reload. Failures propagate back to the caller:
    /// a rejected mutation must surface rather than pretend the invariant
    /// holds.
    fn set_enabled(&self, key: &KeyId, enabled: bool) -> Result<(), KeyPoolError>;

    /// Propagates a runtime key addition to the live pool.
    ///
    /// `docs/specs/console/06-key-pool.md` actions rule 1: an added key
    /// enters the pool active immediately — the mutation is runtime, not
    /// only storage.
    fn add_key(&self, key: &KeyId) -> Result<(), KeyPoolError>;
}

/// A pool inspector for deployments where runtime wiring is absent.
///
/// Reports no keys and drops enablement propagation. Useful in tests and in
/// the bootstrap composition root before the forwarding owner exists.
pub struct NullPoolInspector;

impl PoolInspector for NullPoolInspector {
    fn statuses(&self, _now: UnixSeconds) -> Vec<KeyStatus> {
        Vec::new()
    }

    fn set_enabled(&self, _key: &KeyId, _enabled: bool) -> Result<(), KeyPoolError> {
        Ok(())
    }

    fn add_key(&self, _key: &KeyId) -> Result<(), KeyPoolError> {
        Ok(())
    }
}
