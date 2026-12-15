#![doc = include_str!("../README.md")]

use ocp_console_usecases::{ConsoleUseCases, IdentityDirectory, SessionVerifier};
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use ocp_upstream_contract::UpstreamClient;

/// Console HTTP listener configuration.
pub struct WebConfig {
    bind: String,
    public_base_url: String,
}

impl WebConfig {
    /// Creates validated console listener configuration.
    pub fn new(bind: String, public_base_url: String) -> Result<Self, WebError> {
        let _ = (bind, public_base_url);
        todo!()
    }

    /// Returns the bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }
    /// Returns the public base URL used in redirects.
    pub fn public_base_url(&self) -> &str {
        &self.public_base_url
    }
}

/// Server-rendered htmx console transport.
pub struct ConsoleWeb<S, U, V>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
    V: SessionVerifier + IdentityDirectory,
{
    usecases: ConsoleUseCases<S, U>,
    identity: V,
    config: WebConfig,
}

impl<S, U, V> ConsoleWeb<S, U, V>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
    V: SessionVerifier + IdentityDirectory,
{
    /// Creates the console transport around ports supplied by the composition root.
    pub fn new(storage: S, upstream: U, identity: V, config: WebConfig) -> Self {
        Self {
            usecases: ConsoleUseCases::new(storage, upstream),
            identity,
            config,
        }
    }

    /// Returns console use cases.
    pub fn usecases(&self) -> &ConsoleUseCases<S, U> {
        &self.usecases
    }
    /// Returns the identity adapter implementation.
    pub fn identity(&self) -> &V {
        &self.identity
    }
    /// Returns listener configuration.
    pub fn config(&self) -> &WebConfig {
        &self.config
    }

    /// Serves server-rendered console HTTP until shutdown.
    pub async fn serve(self) -> Result<(), WebError> {
        todo!()
    }
}

/// Console transport startup and rendering failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WebError {
    /// Listener configuration is invalid.
    InvalidConfig,
    /// The listener could not bind or serve.
    ListenFailed,
    /// A template or transport failure escaped request handling.
    RenderFailed,
}

impl WebError {
    /// Returns the stable error class used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidConfig => "invalid_console_config",
            Self::ListenFailed => "console_listen_failed",
            Self::RenderFailed => "console_render_failed",
        }
    }
}
