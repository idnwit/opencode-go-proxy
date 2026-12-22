//! Validation adapters: in-process storage checks and runtime mode selection.
//!
//! `docs/specs/core/06-account-service.md` splits the system so the proxy
//! validates callers either in-process (single-process composition) or
//! through `POST /proxy/auth/validate` (two-service composition). Both sides
//! implement `ocp_edge_api::ValidatePort`; the composition root picks one.
//!
//! Runtime mode selection uses the [`ValidateMode`] enum adapter rather than
//! trait objects, so the selection stays static over concrete adapters.

use std::sync::Arc;

use ocp_edge_api::{DownstreamCredential, ErrorCode, ProxyError, ValidatePort, Validated};
use ocp_kernel_quota::ModelId;
use ocp_storage_contract::{AccountStore, QuotaStore, UsageStore};

use crate::authenticate::{authenticate, enforce_member_quota};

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
