//! Account-service composition: config and the axum router factory.
//!
//! Not a binary — wave 4 wires binaries. The composition root owns adapter
//! selection and passes a concrete service implementing
//! [`crate::AccountOperations`]; this module owns how the surfaces combine
//! into one router.

use std::sync::Arc;

use axum::Router;
use axum::middleware;

use crate::admin::admin_router;
use crate::console_routes::console_router;
use crate::internal::{ServiceAuth, internal_router, require_service_token};
use crate::ops::AccountOperations;
use crate::token::ServiceToken;

/// Injected randomness shared by every surface of the service.
///
/// Must be a cryptographically secure byte source in production; tests
/// inject deterministic bytes. One `Arc` backs both the console token flow
/// and the machine admin token generation, so the single injection point
/// keeps every surface deterministic-core testable.
pub type SharedRandomness = Arc<dyn Fn() -> [u8; 32] + Send + Sync>;

/// Account-service static configuration.
pub struct AccountServiceConfig {
    proxy_token: ServiceToken,
    console_token: ServiceToken,
    admin_keys: Vec<String>,
    bootstrap_admin_emails: Vec<String>,
}

impl AccountServiceConfig {
    /// Creates a development-compatible configuration using one token for
    /// both internal service pairs.
    ///
    /// Production deployments use [`Self::new_pair`]; the single-token shape
    /// exists only for backward compatibility with the original v1 local
    /// configuration. `admin_keys` are the machine keys of `05-admin-api.md`.
    pub fn new(service_token: ServiceToken, admin_keys: Vec<String>) -> Self {
        Self::new_pair(service_token.clone(), service_token, admin_keys)
    }

    /// Creates the production configuration with distinct service-pair tokens.
    ///
    /// `proxy_token` guards `/internal/auth/`, `/internal/usage/`, and
    /// `/internal/pool/`; `console_token` guards `/internal/console/`. Both
    /// enforce the 32-character minimum of `06-account-service.md` through
    /// the [`ServiceToken`] type.
    pub fn new_pair(
        proxy_token: ServiceToken,
        console_token: ServiceToken,
        admin_keys: Vec<String>,
    ) -> Self {
        Self {
            proxy_token,
            console_token,
            admin_keys,
            bootstrap_admin_emails: Vec::new(),
        }
    }

    /// Sets the bootstrap admin emails used at member provisioning.
    ///
    /// First-sign-in provisioning resolves the initial role server-side
    /// (`docs/specs/console/01-identity.md` bootstrap rule): a provisioned
    /// member whose email is listed enters as admin, every other as member.
    /// The role never arrives from the console client — the trusted-member
    /// channel authenticates identity, never privilege.
    pub fn with_bootstrap_admins(mut self, emails: Vec<String>) -> Self {
        self.bootstrap_admin_emails = emails;
        self
    }

    /// Returns the bootstrap admin emails.
    pub fn bootstrap_admin_emails(&self) -> &[String] {
        &self.bootstrap_admin_emails
    }

    /// Returns the proxy-pair inter-service token.
    pub fn proxy_token(&self) -> &ServiceToken {
        &self.proxy_token
    }

    /// Returns the console-pair inter-service token.
    pub fn console_token(&self) -> &ServiceToken {
        &self.console_token
    }

    /// Returns the configured machine admin keys.
    pub fn admin_keys(&self) -> &[String] {
        &self.admin_keys
    }
}

/// Builds the account-service router over a concrete operation service.
///
/// The proxy-facing and console-facing `/internal/` surfaces each sit behind
/// their own service-pair token middleware. The `/admin/` surface keeps its
/// own machine-key authentication and never accepts either service token.
pub fn account_router<A>(config: &AccountServiceConfig, ops: Arc<A>) -> Router
where
    A: AccountOperations + Send + Sync + 'static,
{
    let internal = internal_router::<A>(Arc::clone(&ops)).layer(middleware::from_fn_with_state(
        Arc::new(ServiceAuth {
            token: config.proxy_token().clone(),
        }),
        require_service_token,
    ));
    let console = console_router::<A>(Arc::clone(&ops)).layer(middleware::from_fn_with_state(
        Arc::new(ServiceAuth {
            token: config.console_token().clone(),
        }),
        require_service_token,
    ));
    let admin = admin_router::<A>(ops, config.admin_keys());
    internal.merge(console).merge(admin)
}
