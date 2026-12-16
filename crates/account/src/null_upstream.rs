//! Provider-neutral upstream stub.
//!
//! The account service never opens upstream exchanges: it is provider-neutral
//! by spec rule 1, and meter snapshots arrive through pool sync rather than
//! upstream polling (`06-account-service.md` pool-sync rule 6). This stub
//! exists only because the reused console use-case assemblies are generic
//! over the upstream port; every method fails `Unreachable` and no console
//! endpoint served here exercises it.

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

/// An upstream client that never reaches anything.
pub struct NullUpstream;

/// An exchange that never carries a byte.
pub struct NullExchange;

impl UpstreamExchange for NullExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        Err(UpstreamError::Unreachable)
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        Ok(())
    }
}

impl UpstreamClient for NullUpstream {
    type Exchange = NullExchange;

    async fn open_exchange(
        &self,
        _request: UpstreamRequest,
        _credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        Err(UpstreamError::Unreachable)
    }

    async fn model_catalog(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        Err(UpstreamError::Unreachable)
    }

    async fn usage(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<UpstreamUsage, UpstreamError> {
        Err(UpstreamError::Unreachable)
    }
}
