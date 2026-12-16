//! Account-service composition: config and the axum router factory.
//!
//! Not a binary — wave 4 wires binaries. The composition root owns adapter
//! selection and erases a concrete [`crate::AccountCore`] through
//! [`crate::erase_account!`]; this module owns how the erased surfaces
//! combine into one router.

use std::sync::Arc;

use axum::Router;
use axum::middleware;

use crate::admin::admin_router;
use crate::console::console_router;
use crate::internal::{ServiceAuth, internal_router, require_service_token};
use crate::ops::AccountOps;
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
    service_token: ServiceToken,
    admin_keys: Vec<String>,
    bootstrap_admin_emails: Vec<String>,
}

impl AccountServiceConfig {
    /// Creates the service configuration.
    ///
    /// `service_token` is the inter-service credential of
    /// `06-account-service.md` (at least 32 characters, enforced by the
    /// type). `admin_keys` are the machine keys of `05-admin-api.md`,
    /// unchanged in auth shape from the single-process edge.
    pub fn new(service_token: ServiceToken, admin_keys: Vec<String>) -> Self {
        Self {
            service_token,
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

    /// Returns the inter-service token.
    pub fn service_token(&self) -> &ServiceToken {
        &self.service_token
    }

    /// Returns the configured machine admin keys.
    pub fn admin_keys(&self) -> &[String] {
        &self.admin_keys
    }
}

/// Builds the account-service router over erased operations.
///
/// The merged `/internal/` surface — the proxy-facing endpoints plus the
/// console endpoints — sits behind the service-token middleware. The
/// `/admin/` surface keeps its own machine-key authentication and never
/// accepts the service token.
pub fn account_router(config: &AccountServiceConfig, ops: AccountOps) -> Router {
    let ops = Arc::new(ops);
    let internal = internal_router(Arc::clone(&ops));
    let console = console_router(Arc::clone(&ops));
    let internal_all = internal
        .merge(console)
        .layer(middleware::from_fn_with_state(
            Arc::new(ServiceAuth {
                token: config.service_token().clone(),
            }),
            require_service_token,
        ));
    let admin = admin_router(ops, config.admin_keys());
    internal_all.merge(admin)
}
