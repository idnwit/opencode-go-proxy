#![doc = include_str!("../README.md")]

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

/// Static opencode-go client configuration.
pub struct OpenCodeGoConfig {
    base_url: String,
    user_agent: String,
}

impl OpenCodeGoConfig {
    /// Creates validated client configuration.
    pub fn new(base_url: String, user_agent: String) -> Result<Self, OpenCodeGoConfigError> {
        let _ = (base_url, user_agent);
        todo!()
    }

    /// Returns the upstream base URL.
    pub fn base_url(&self) -> &str {
        &self.base_url
    }
    /// Returns the proxy user-agent prefix.
    pub fn user_agent(&self) -> &str {
        &self.user_agent
    }
}

/// Configuration failures for the opencode-go adapter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum OpenCodeGoConfigError {
    /// The base URL is not a valid HTTPS URL.
    InvalidBaseUrl,
    /// The user agent is empty.
    InvalidUserAgent,
}

/// Concrete opencode-go upstream client.
pub struct OpenCodeGoClient {
    config: OpenCodeGoConfig,
}

impl OpenCodeGoClient {
    /// Creates a client handle; no network connection is opened eagerly.
    pub fn new(config: OpenCodeGoConfig) -> Self {
        Self { config }
    }

    /// Returns client configuration.
    pub fn config(&self) -> &OpenCodeGoConfig {
        &self.config
    }
}

/// One live opencode-go response exchange.
pub struct OpenCodeGoExchange {
    finished: bool,
}

impl OpenCodeGoExchange {
    /// Creates an exchange shell.
    pub fn new() -> Self {
        Self { finished: false }
    }

    /// Returns whether the stream has reached end-of-body.
    pub fn finished(&self) -> bool {
        self.finished
    }
}

impl Default for OpenCodeGoExchange {
    fn default() -> Self {
        Self::new()
    }
}

impl UpstreamExchange for OpenCodeGoExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        todo!()
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        todo!()
    }
}

impl UpstreamClient for OpenCodeGoClient {
    type Exchange = OpenCodeGoExchange;

    async fn open_exchange(
        &self,
        request: UpstreamRequest,
        credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        let _ = (request, credential);
        todo!()
    }

    async fn model_catalog(
        &self,
        credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        let _ = credential;
        todo!()
    }

    async fn usage(&self, credential: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        let _ = credential;
        todo!()
    }
}
