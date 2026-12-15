#![doc = include_str!("../README.md")]

use std::fmt;

use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, SessionToken,
    SessionVerifier,
};

/// Clerk backend secret used for profile lookup and session revocation.
pub struct ClerkSecret {
    value: String,
}

impl ClerkSecret {
    /// Creates a redacting Clerk secret wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns the secret only for calls to the Clerk backend API.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for ClerkSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClerkSecret(<redacted>)")
    }
}

/// Clerk adapter configuration.
pub struct ClerkConfig {
    frontend_api: String,
    backend_api: String,
    secret: ClerkSecret,
    bootstrap_admin_emails: Vec<String>,
}

impl ClerkConfig {
    /// Creates validated Clerk configuration.
    pub fn new(
        frontend_api: String,
        backend_api: String,
        secret: ClerkSecret,
        bootstrap_admin_emails: Vec<String>,
    ) -> Result<Self, ClerkConfigError> {
        let _ = (frontend_api, backend_api, secret, bootstrap_admin_emails);
        todo!()
    }

    /// Returns the Clerk frontend API base URL.
    pub fn frontend_api(&self) -> &str {
        &self.frontend_api
    }
    /// Returns the Clerk backend API base URL.
    pub fn backend_api(&self) -> &str {
        &self.backend_api
    }
    /// Returns the backend secret.
    pub fn secret(&self) -> &ClerkSecret {
        &self.secret
    }
    /// Returns bootstrap admin emails.
    pub fn bootstrap_admin_emails(&self) -> &[String] {
        &self.bootstrap_admin_emails
    }
}

/// Clerk configuration failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClerkConfigError {
    /// A Clerk URL is invalid.
    InvalidUrl,
    /// No bootstrap admin email is configured.
    MissingBootstrapAdmin,
}

/// Concrete Clerk identity adapter.
pub struct ClerkClient {
    config: ClerkConfig,
}

impl ClerkClient {
    /// Creates a Clerk client handle; no network call is made eagerly.
    pub fn new(config: ClerkConfig) -> Self {
        Self { config }
    }

    /// Returns adapter configuration.
    pub fn config(&self) -> &ClerkConfig {
        &self.config
    }
}

impl SessionVerifier for ClerkClient {
    async fn verify(&self, token: &SessionToken) -> Result<Option<ConsoleIdentity>, ConsoleError> {
        let _ = token;
        todo!()
    }
}

impl IdentityDirectory for ClerkClient {
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError> {
        let _ = subject;
        todo!()
    }

    async fn revoke_session(&self, session_id: &str) -> Result<(), ConsoleError> {
        let _ = session_id;
        todo!()
    }
}
