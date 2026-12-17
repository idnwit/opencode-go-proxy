//! The validation port: start-of-request authentication plus quota verdict.
//!
//! `docs/specs/core/06-account-service.md` splits the system so the proxy
//! validates callers either in-process (single-process composition) or
//! through `POST /proxy/auth/validate` (two-service composition). The forwarder
//! consumes exactly this port and never knows which mode serves it; the
//! composition root picks the adapter. Both adapters must implement the same
//! fail-closed semantics: unknown or disabled keys reject `401`, exhausted
//! quota rejects `429`, and an unverifiable validation rejects `503`.
//!
//! The port declares `+ Send` RPITIT futures, matching the workspace port
//! style: it is consumed statically by the generic forwarder. Runtime mode
//! selection uses the [`ValidateMode`] enum adapter rather than trait
//! objects, so the selection stays static over concrete adapters.

use std::future::Future;
use std::sync::Arc;

use ocp_edge_api::{DownstreamCredential, ErrorCode, ProxyError};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_quota::ModelId;
use ocp_storage_contract::{AccountStore, QuotaStore, UsageStore};

use crate::authenticate::{authenticate, enforce_member_quota};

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

/// In-process validation adapter: hash lookup, enablement, and virtual-quota
/// enforcement against storage, exactly the pre-split forwarding behavior.
///
/// Last-use token tracking rides along here because it is local-storage
/// convenience the remote mode cannot offer; it remains best-effort and never
/// fails a request.
pub struct LocalValidate<S> {
    storage: Arc<S>,
}

impl<S> LocalValidate<S> {
    /// Creates the in-process adapter over the storage port implementation.
    pub fn new(storage: Arc<S>) -> Self {
        Self { storage }
    }
}

impl<S> ValidatePort for LocalValidate<S>
where
    S: AccountStore + UsageStore + QuotaStore + Send + Sync,
{
    async fn validate(
        &self,
        credential_plaintext: &str,
        model: &str,
        now_unix: u64,
    ) -> Result<Validated, ProxyError> {
        let credential = DownstreamCredential::new(credential_plaintext.to_owned());
        let auth = authenticate(self.storage.as_ref(), &credential).await?;
        // Last-use tracking is operator convenience, never worth failing a
        // request over.
        if let Err(error) = self.storage.touch_token(auth.token.id(), now_unix).await {
            tracing::debug!(code = error.code(), "token touch failed; continuing");
        }
        let model_id = ModelId::new(model)
            .map_err(|_| ProxyError::new(ErrorCode::ValidationError, "model id invalid"))?;
        enforce_member_quota(self.storage.as_ref(), &auth.member, &model_id, now_unix).await?;
        let trace_enabled = auth.member.trace_enabled() || auth.token.trace_enabled();
        Ok(
            Validated::new(auth.member.id().clone(), auth.token.id().clone())
                .with_trace_enabled(trace_enabled),
        )
    }
}

/// Runtime mode selection between the local and remote validation adapters.
///
/// The composition root learns the mode from configuration at boot, so the
/// forwarder's single concrete type must cover both branches; enum
/// delegation keeps the decision static while the choice stays runtime.
pub enum ValidateMode<L, R> {
    /// In-process validation against local storage.
    Local(L),
    /// Validation through the console service `/proxy/` API.
    Remote(R),
}

impl<L, R> ValidatePort for ValidateMode<L, R>
where
    L: ValidatePort + Send + Sync,
    R: ValidatePort + Send + Sync,
{
    async fn validate(
        &self,
        credential_plaintext: &str,
        model: &str,
        now_unix: u64,
    ) -> Result<Validated, ProxyError> {
        match self {
            Self::Local(local) => local.validate(credential_plaintext, model, now_unix).await,
            Self::Remote(remote) => remote.validate(credential_plaintext, model, now_unix).await,
        }
    }
}
