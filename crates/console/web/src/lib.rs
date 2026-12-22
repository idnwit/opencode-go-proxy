#![doc = include_str!("../README.md")]

#[cfg(test)]
mod alias_tests;
mod components;
#[cfg(test)]
mod degraded_tests;
mod fmt;
mod handlers;
mod handlers_admin;
mod handlers_alias_target_form;
mod handlers_aliases;
mod handlers_pool;
mod handlers_pool_key;
mod handlers_session;
mod handlers_teams;
mod handlers_token;
mod ops;
mod ops_aliases;
mod ops_web;
#[cfg(test)]
mod page_tests;
mod pages;
#[cfg(test)]
mod pool_key_tests;
#[cfg(test)]
mod pool_tests;
mod routes;
mod routes_aliases;
mod routes_static;
mod shell;
mod ssr;
mod svg;
#[cfg(test)]
mod team_usage_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod testsupport;
#[cfg(test)]
mod token_usage_tests;
mod trace_messages;

pub use ops::{ConsoleAliasOperations, ConsoleOperations};

use std::sync::Arc;

use ocp_console_usecases::{
    ConsoleUseCases, IdentityDirectory, LiveRequestLog, PoolRuntime, SessionVerifier,
};
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use ocp_upstream_contract::UpstreamClient;

/// Console HTTP listener configuration.
#[derive(Clone)]
pub struct WebConfig {
    bind: String,
    public_base_url: String,
    clerk_frontend_api: String,
    sign_in_url: String,
    dev_auth: bool,
    edge_public_url: Option<String>,
}

impl WebConfig {
    /// Creates validated console listener configuration.
    pub fn new(bind: String, public_base_url: String) -> Result<Self, WebError> {
        if bind.trim().is_empty() || !bind.contains(':') {
            return Err(WebError::InvalidConfig);
        }
        if !(public_base_url.starts_with("https://") || public_base_url.starts_with("http://")) {
            return Err(WebError::InvalidConfig);
        }
        Ok(Self {
            bind,
            public_base_url: public_base_url.trim_end_matches('/').to_owned(),
            clerk_frontend_api: String::new(),
            sign_in_url: "/sign-in".to_owned(),
            dev_auth: false,
            edge_public_url: None,
        })
    }

    /// Sets Clerk endpoints used by the handshake flow.
    pub fn with_clerk(mut self, frontend_api: &str, sign_in_url: &str) -> Self {
        self.clerk_frontend_api = frontend_api.trim_end_matches('/').to_owned();
        self.sign_in_url = sign_in_url.to_owned();
        self
    }

    /// Sets the display-only proxy edge URL rendered on the integration
    /// guide page (`docs/specs/console/07-integration-guide.md` rule 4).
    /// It influences no routing or auth behavior.
    pub fn with_edge_public_url(mut self, url: &str) -> Self {
        self.edge_public_url = Some(url.trim_end_matches('/').to_owned());
        self
    }

    /// Marks the console as dev-mode: requests without a session cookie are
    /// still passed to the identity adapter, which in dev mode verifies every
    /// request as the configured dev member
    /// (`docs/specs/console/01-identity.md` dev-mode rule 1).
    pub fn with_dev_auth(mut self) -> Self {
        self.dev_auth = true;
        self
    }

    /// Returns whether the console runs in dev-auth mode.
    pub fn dev_auth(&self) -> bool {
        self.dev_auth
    }

    /// Returns the bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }
    /// Returns the public base URL used in redirects.
    pub fn public_base_url(&self) -> &str {
        &self.public_base_url
    }
    /// Returns the Clerk frontend API used in handshake redirects.
    pub fn clerk_frontend_api(&self) -> &str {
        &self.clerk_frontend_api
    }
    /// Returns the Clerk-hosted sign-in URL.
    pub fn sign_in_url(&self) -> &str {
        &self.sign_in_url
    }
    /// Returns the display-only proxy edge URL for the integration guide.
    pub fn edge_public_url(&self) -> Option<&str> {
        self.edge_public_url.as_deref()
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
    bootstrap_admin_emails: Vec<String>,
}

impl<S, U, V> ConsoleWeb<S, U, V>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
    U: UpstreamClient,
    V: SessionVerifier + IdentityDirectory,
{
    /// Creates the console transport around ports supplied by the composition root.
    pub fn new(
        storage: S,
        upstream: U,
        identity: V,
        _config: WebConfig,
        randomness: ocp_console_usecases::RandomnessSource,
        clock: ocp_console_usecases::ClockSource,
        pool: Box<dyn PoolRuntime>,
    ) -> Self {
        Self {
            usecases: ConsoleUseCases::new(storage, upstream, randomness, clock, pool),
            identity,
            bootstrap_admin_emails: Vec::new(),
        }
    }

    /// Returns console use cases.
    pub fn usecases(&self) -> &ConsoleUseCases<S, U> {
        &self.usecases
    }

    /// Sets the emails that enter as admins at provisioning; without them no
    /// sign-in grants the admin role.
    pub fn with_bootstrap_admins(mut self, emails: Vec<String>) -> Self {
        self.bootstrap_admin_emails = emails;
        self
    }

    /// Attaches a live in-memory request log for `/requests`, dashboard recent
    /// rows, and member detail history.
    pub fn with_live_requests(mut self, log: Arc<dyn LiveRequestLog>) -> Self {
        self.usecases.set_live_requests(log);
        self
    }

    /// Attaches the provider metadata/validation port used by admin forms.
    pub fn with_provider_catalog(
        mut self,
        catalog: std::sync::Arc<dyn ocp_upstream_contract::ProviderCatalog>,
    ) -> Self {
        self.usecases.set_provider_catalog(catalog);
        self
    }
    pub(crate) fn bootstrap_admin_emails(&self) -> &[String] {
        &self.bootstrap_admin_emails
    }

    /// Returns the identity adapter implementation.
    pub(crate) fn identity(&self) -> &V {
        &self.identity
    }
}

/// Builds the axum router over a concrete [`ConsoleOperations`] service;
/// exposed for in-process testing.
///
/// Composition roots pass a concrete [`ConsoleWeb`]; axum state erases only the router state
/// type, never the service's futures.
pub fn console_router<B: ConsoleOperations>(ops: B, config: WebConfig) -> axum::Router {
    routes::build(ops, config)
}

/// Percent-encodes one URL query value.
pub(crate) fn url_encode(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len() + 8);
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            other => encoded.push_str(&format!("%{other:02X}")),
        }
    }
    encoded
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
