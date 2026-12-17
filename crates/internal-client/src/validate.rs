//! The remote validation adapter: `ValidatePort` over
//! `POST /proxy/auth/validate`.
//!
//! Implements the fail-closed mapping of
//! `docs/specs/core/06-account-service.md` auth-validate rules 5-6:
//! unreachable or malformed validation rejects `503`, unknown or disabled
//! keys reject `401`, an exhausted quota verdict rejects `429` naming the
//! dimension and reset instant. The plaintext key never crosses the wire —
//! only its SHA-256 hash.

use ocp_edge_api::{ErrorCode, ProxyError};
use ocp_edge_forward::{ValidatePort, Validated};
use ocp_internal_api::{KeyHash, QuotaVerdict, ValidateRequest, ValidateResponse};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use sha2::Digest;

use crate::client::InternalClient;

/// Validation adapter calling the console service `/proxy/` API.
pub struct RemoteValidate {
    client: InternalClient,
}

impl RemoteValidate {
    /// Creates the remote adapter over one internal-api client.
    pub fn new(client: InternalClient) -> Self {
        Self { client }
    }
}

/// The downstream rejection of any validation failure: fail closed `503`.
fn unreachable() -> ProxyError {
    ProxyError::new(
        ErrorCode::ConsoleServiceUnreachableError,
        "console service unreachable; validation failed closed",
    )
}

fn unauthenticated() -> ProxyError {
    ProxyError::new(
        ErrorCode::UnauthenticatedError,
        "missing or unknown downstream key",
    )
}

impl ValidatePort for RemoteValidate {
    async fn validate(
        &self,
        credential_plaintext: &str,
        model: &str,
        _now_unix: u64,
    ) -> Result<Validated, ProxyError> {
        let digest = sha2::Sha256::digest(credential_plaintext.as_bytes());
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&digest);
        let request = ValidateRequest::new(KeyHash::from_bytes(bytes), model);
        let response = self.client.validate(&request).await.map_err(|error| {
            tracing::warn!(code = error.code(), "remote validation failed closed");
            unreachable()
        })?;
        match response {
            ValidateResponse::UnknownKey => Err(unauthenticated()),
            ValidateResponse::Known {
                user_id,
                downstream_key_id,
                enabled,
                quota,
                trace_enabled,
            } => {
                if !enabled {
                    return Err(unauthenticated());
                }
                if let QuotaVerdict::Deny {
                    dimension,
                    resets_at_unix,
                } = quota
                {
                    return Err(ProxyError::new(
                        ErrorCode::QuotaExceededError,
                        format!("quota exhausted for {dimension}, resets at {resets_at_unix}"),
                    ));
                }
                Ok(Validated::new(
                    UserId::new(user_id),
                    DownstreamKeyId::new(downstream_key_id),
                )
                .with_trace_enabled(trace_enabled))
            }
        }
    }
}
