// roadmap: RM-A4
//! The type-level provider registry: one cloneable upstream handle per
//! registered provider, unified behind a single enum so per-provider
//! forwarders share one concrete type.
//!
//! `docs/architecture/07-provider-plugging.md`: providers extend the system
//! horizontally — registering one means adding one variant here plus its
//! composition wiring, never a core conditional. The enum is exhaustive at
//! compile time, which is exactly what the static registry wants: adding a
//! provider without wiring its dispatch is a compile error, not a runtime
//! surprise.

use std::collections::HashSet;
use std::sync::Arc;

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};
use ocp_upstream_deepseek::{DeepSeekClient, DeepSeekExchange};
use ocp_upstream_local_openai::{LocalOpenAiClient, LocalOpenAiExchange};
use ocp_upstream_opencode_go::{OpenCodeGoClient, OpenCodeGoExchange};

/// The registered provider ids of `docs/specs/core/08-provider-routing.md`.
pub(crate) const PROVIDER_OPENCODE_GO: &str = "opencode-go";
pub(crate) const PROVIDER_DEEPSEEK: &str = "deepseek";
pub(crate) const PROVIDER_LOCAL_OPENAI: &str = "local-openai";

/// Cloneable upstream handle dispatching to one registered provider client.
#[derive(Clone)]
enum ProviderClient {
    /// The opencode-go subscription upstream.
    OpenCodeGo(Arc<OpenCodeGoClient>),
    /// The DeepSeek pay-as-you-go upstream.
    DeepSeek(Arc<DeepSeekClient>),
    /// A local OpenAI-compatible upstream.
    LocalOpenAi(Arc<LocalOpenAiClient>),
}

#[derive(Clone)]
pub struct SharedUpstream {
    inner: ProviderClient,
    clients: Arc<parking_lot::RwLock<Option<std::collections::HashMap<String, ProviderClient>>>>,
}

impl SharedUpstream {
    pub(crate) fn replace_clients(
        &self,
        clients: std::collections::HashMap<String, SharedUpstream>,
    ) {
        *self.clients.write() = Some(
            clients
                .into_iter()
                .map(|(secret, client)| (secret, client.inner))
                .collect(),
        );
    }

    /// Resolves the client bound to one credential.
    ///
    /// A miss means pool sync swapped the key material mid-request. No
    /// provider rejected the credential, so the miss must stay retryable:
    /// `InvalidCredential` would disable a good key until an admin steps in.
    fn client_for(&self, credential: &UpstreamCredential) -> Result<ProviderClient, UpstreamError> {
        match &*self.clients.read() {
            Some(clients) => clients
                .get(credential.expose())
                .cloned()
                .ok_or(UpstreamError::Unreachable),
            None => Ok(self.inner.clone()),
        }
    }

    /// Creates a shared upstream handle from the opencode-go client.
    pub(crate) fn from_opencode_go(client: OpenCodeGoClient) -> Self {
        Self {
            inner: ProviderClient::OpenCodeGo(Arc::new(client)),
            clients: Arc::default(),
        }
    }

    /// Creates a shared upstream handle from the DeepSeek client.
    pub(crate) fn from_deepseek(client: DeepSeekClient) -> Self {
        Self {
            inner: ProviderClient::DeepSeek(Arc::new(client)),
            clients: Arc::default(),
        }
    }

    /// Creates a shared upstream handle from the local-openai client.
    pub(crate) fn from_local_openai(client: LocalOpenAiClient) -> Self {
        Self {
            inner: ProviderClient::LocalOpenAi(Arc::new(client)),
            clients: Arc::default(),
        }
    }
}

/// The live exchange of one registered provider, dispatched by variant.
pub enum SharedExchange {
    /// An opencode-go exchange.
    OpenCodeGo(OpenCodeGoExchange),
    /// A DeepSeek exchange.
    DeepSeek(DeepSeekExchange),
    /// A local-openai exchange.
    LocalOpenAi(LocalOpenAiExchange),
}

impl UpstreamExchange for SharedExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        match self {
            Self::OpenCodeGo(exchange) => exchange.next_chunk().await,
            Self::DeepSeek(exchange) => exchange.next_chunk().await,
            Self::LocalOpenAi(exchange) => exchange.next_chunk().await,
        }
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        match self {
            Self::OpenCodeGo(exchange) => exchange.cancel().await,
            Self::DeepSeek(exchange) => exchange.cancel().await,
            Self::LocalOpenAi(exchange) => exchange.cancel().await,
        }
    }
}

impl UpstreamClient for SharedUpstream {
    fn priced_models(
        &self,
        credential: &UpstreamCredential,
        catalog_bytes: &[u8],
    ) -> Vec<ocp_upstream_contract::PricedModel> {
        match self.client_for(credential) {
            Ok(ProviderClient::OpenCodeGo(client)) => {
                client.priced_models(credential, catalog_bytes)
            }
            Ok(ProviderClient::DeepSeek(client)) => client.priced_models(credential, catalog_bytes),
            Ok(ProviderClient::LocalOpenAi(client)) => {
                client.priced_models(credential, catalog_bytes)
            }
            Err(_) => Vec::new(),
        }
    }

    type Exchange = SharedExchange;

    async fn open_exchange(
        &self,
        request: UpstreamRequest,
        credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        match self.client_for(credential)? {
            ProviderClient::OpenCodeGo(client) => {
                let (head, exchange) = client.open_exchange(request, credential).await?;
                Ok((head, SharedExchange::OpenCodeGo(exchange)))
            }
            ProviderClient::DeepSeek(client) => {
                let (head, exchange) = client.open_exchange(request, credential).await?;
                Ok((head, SharedExchange::DeepSeek(exchange)))
            }
            ProviderClient::LocalOpenAi(client) => {
                let (head, exchange) = client.open_exchange(request, credential).await?;
                Ok((head, SharedExchange::LocalOpenAi(exchange)))
            }
        }
    }

    async fn model_catalog(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        match self.client_for(credential)? {
            ProviderClient::OpenCodeGo(client) => client.model_catalog(credential).await,
            ProviderClient::DeepSeek(client) => client.model_catalog(credential).await,
            ProviderClient::LocalOpenAi(client) => client.model_catalog(credential).await,
        }
    }

    async fn usage(&self, credential: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        match self.client_for(credential)? {
            ProviderClient::OpenCodeGo(client) => client.usage(credential).await,
            ProviderClient::DeepSeek(client) => client.usage(credential).await,
            ProviderClient::LocalOpenAi(client) => client.usage(credential).await,
        }
    }

    async fn free_models(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<HashSet<String>, UpstreamError> {
        match self.client_for(credential)? {
            ProviderClient::OpenCodeGo(client) => client.free_models(credential).await,
            ProviderClient::DeepSeek(client) => client.free_models(credential).await,
            ProviderClient::LocalOpenAi(client) => client.free_models(credential).await,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ocp_upstream_opencode_go::OpenCodeGoConfig;

    use super::*;

    #[tokio::test]
    async fn swapped_out_material_is_not_a_credential_rejection() {
        let config = OpenCodeGoConfig::new("http://127.0.0.1:1".to_owned(), "test".to_owned())
            .expect("config");
        let upstream =
            SharedUpstream::from_opencode_go(OpenCodeGoClient::new(config).expect("client"));
        // Pool sync swapped the key material while a request still holds the
        // old one: no upstream ever judged that credential.
        upstream.replace_clients(HashMap::new());
        let old = UpstreamCredential::new("oc_sk_swapped_out_material".to_owned());
        let request = UpstreamRequest::new(
            "/openai/v1/responses".to_owned(),
            vec![],
            vec![],
            "session".to_owned(),
            "agent".to_owned(),
        )
        .expect("request");
        assert_eq!(
            upstream.open_exchange(request, &old).await.err(),
            Some(UpstreamError::Unreachable),
            "case=retryable-not-invalid-credential"
        );
    }
}
