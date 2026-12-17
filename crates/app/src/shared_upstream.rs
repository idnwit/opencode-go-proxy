//! Cloneable upstream-client handle used only by the composition root.

use std::collections::HashSet;
use std::sync::Arc;

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamRequest,
    UpstreamResponseHead, UpstreamUsage,
};
use ocp_upstream_opencode_go::{OpenCodeGoClient, OpenCodeGoExchange};

/// Cloneable handle sharing the one opencode-go HTTP client connection pool.
#[derive(Clone)]
pub struct SharedUpstream {
    inner: Arc<OpenCodeGoClient>,
}

impl SharedUpstream {
    /// Creates a shared upstream handle from the concrete v1 client.
    pub(crate) fn new(client: OpenCodeGoClient) -> Self {
        Self {
            inner: Arc::new(client),
        }
    }
}

impl UpstreamClient for SharedUpstream {
    type Exchange = OpenCodeGoExchange;

    async fn open_exchange(
        &self,
        request: UpstreamRequest,
        credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        self.inner.open_exchange(request, credential).await
    }

    async fn model_catalog(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        self.inner.model_catalog(credential).await
    }

    async fn usage(&self, credential: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        self.inner.usage(credential).await
    }

    async fn free_models(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<HashSet<String>, UpstreamError> {
        self.inner.free_models(credential).await
    }
}
