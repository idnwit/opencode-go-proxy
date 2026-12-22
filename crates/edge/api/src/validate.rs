//! The validation port: start-of-request authentication plus quota verdict.
//!
//! The forwarder consumes exactly this port and never knows which adapter
//! serves it (`docs/specs/core/06-account-service.md`). Every adapter must
//! implement the same fail-closed semantics: unknown or disabled keys reject
//! `401`, exhausted quota rejects `429`, and an unverifiable validation
//! rejects `503`.
//!
//! The port declares `+ Send` RPITIT futures, matching the workspace port
//! style: it is consumed statically by the generic forwarder.

use std::future::Future;

use ocp_kernel_accounts::{DownstreamKeyId, UserId};

use crate::ProxyError;

/// The validated principal of one downstream request.
///
/// Only identifiers cross this boundary: the forwarder needs the member id
/// and downstream key id for session synthesis and usage attribution, never
/// the member record itself.
pub struct Validated {
    user_id: UserId,
    downstream_key_id: DownstreamKeyId,
    trace_enabled: bool,
}

impl Validated {
    /// Creates a validated principal from already-parsed identifiers.
    pub fn new(user_id: UserId, downstream_key_id: DownstreamKeyId) -> Self {
        Self {
            user_id,
            downstream_key_id,
            trace_enabled: false,
        }
    }

    /// Sets whether request tracing is enabled for this validated principal.
    pub fn with_trace_enabled(mut self, trace_enabled: bool) -> Self {
        self.trace_enabled = trace_enabled;
        self
    }

    /// Returns the internal member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }

    /// Returns the downstream key id.
    pub fn downstream_key_id(&self) -> &DownstreamKeyId {
        &self.downstream_key_id
    }

    /// Returns whether request tracing is enabled for this principal or key.
    pub fn trace_enabled(&self) -> bool {
        self.trace_enabled
    }
}

/// Start-of-request validation port consumed by the forwarder.
///
/// Implementations must fail closed: any inability to reach a verdict is a
/// rejection, never an allow. `model` is the requested model id (or the
/// forwarder's unknown-model fallback) so per-model quota dimensions enforce
/// synchronously per spec rule 2.
pub trait ValidatePort {
    /// Validates one plaintext downstream credential for one model.
    fn validate(
        &self,
        credential_plaintext: &str,
        model: &str,
        now_unix: u64,
    ) -> impl Future<Output = Result<Validated, ProxyError>> + Send;
}
