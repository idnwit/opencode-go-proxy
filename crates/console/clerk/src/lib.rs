#![doc = include_str!("../README.md")]

mod devauth;
mod directory;
mod handshake;
mod jwks;
mod key;
#[cfg(test)]
mod tests;
mod verify;

use std::fmt;

pub use devauth::{DevAuth, DevAuthConfig, DevAuthConfigError};
pub use handshake::{
    HandshakeDecision, decide_handshake, decide_handshake_with_dev_browser, handshake_url,
    handshake_url_with_dev_browser, strip_clerk_query_params,
};
pub use jwks::JwksCache;
pub use key::{
    ClerkKeyEnv, PublishableKey, PublishableKeyError, derive_sign_in_url, parse_secret_key_env,
};
pub use verify::{Claims, VerifyOutcome};

use ocp_console_usecases::{ConsoleIdentity, SessionVerdict};

/// Clock leeway in seconds accepted on `nbf` and `exp`.
///
/// `docs/specs/console/01-identity.md` verification rule 2.
pub const CLOCK_LEEWAY_SECS: u64 = 30;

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
    ///
    /// `docs/specs/console/01-identity.md` rule 3: the console refuses to
    /// start without at least one bootstrap admin email in config.
    pub fn new(
        frontend_api: String,
        backend_api: String,
        secret: ClerkSecret,
        bootstrap_admin_emails: Vec<String>,
    ) -> Result<Self, ClerkConfigError> {
        if !valid_clerk_url(&frontend_api) || !valid_clerk_url(&backend_api) {
            return Err(ClerkConfigError::InvalidUrl);
        }
        if bootstrap_admin_emails.is_empty()
            || bootstrap_admin_emails
                .iter()
                .any(|email| !email.contains('@'))
        {
            return Err(ClerkConfigError::MissingBootstrapAdmin);
        }
        Ok(Self {
            frontend_api: frontend_api.trim_end_matches('/').to_owned(),
            backend_api: backend_api.trim_end_matches('/').to_owned(),
            secret,
            bootstrap_admin_emails,
        })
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

/// Clerk API base URLs require HTTPS outside loopback, matching the
/// composition root's service-URL rule: plaintext Clerk traffic is only
/// acceptable against in-process test fixtures on loopback.
fn valid_clerk_url(url: &str) -> bool {
    let rest = if let Some(rest) = url.strip_prefix("https://") {
        rest
    } else if let Some(rest) = url.strip_prefix("http://") {
        let Some(host) = host_part(rest) else {
            return false;
        };
        return loopback_host(host);
    } else {
        return false;
    };
    host_part(rest).is_some()
}

/// Extracts the host portion of a URL authority, rejecting userinfo and
/// empty hosts. Returns `None` for malformed authorities.
fn host_part(authority_and_path: &str) -> Option<&str> {
    let authority = authority_and_path.split('/').next()?;
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    if let Some(bracketed) = authority.strip_prefix('[') {
        let end = bracketed.find(']')?;
        return Some(&bracketed[..end]);
    }
    let host = authority.split(':').next()?;
    if host.is_empty() { None } else { Some(host) }
}

fn loopback_host(host: &str) -> bool {
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|address| address.is_loopback())
}

/// Clerk configuration failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClerkConfigError {
    /// A Clerk URL is invalid.
    InvalidUrl,
    /// No bootstrap admin email is configured.
    MissingBootstrapAdmin,
}

impl ClerkConfigError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidUrl => "invalid_clerk_url",
            Self::MissingBootstrapAdmin => "missing_bootstrap_admin",
        }
    }
}

/// Total timeout of every Clerk HTTP call in seconds.
///
/// Identity verification and lazy provisioning sit on user-facing navigation;
/// an unbounded Clerk read would otherwise pin those handlers open when the
/// provider stalls. `reqwest`'s timeout covers connect, headers, and body.
const CLERK_HTTP_TIMEOUT_SECS: u64 = 5;

/// Concrete Clerk identity adapter: JWKS verification plus backend directory.
pub struct ClerkClient {
    config: ClerkConfig,
    jwks: JwksCache,
    http: reqwest::Client,
}

impl ClerkClient {
    /// Creates a Clerk client handle; no network call is made eagerly.
    pub fn new(config: ClerkConfig) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(CLERK_HTTP_TIMEOUT_SECS))
            .build()
            .expect("clerk http client builder is static and must build");
        let jwks = JwksCache::new(config.frontend_api().to_owned(), http.clone());
        Self { config, jwks, http }
    }

    /// Returns adapter configuration.
    pub fn config(&self) -> &ClerkConfig {
        &self.config
    }

    /// Returns the JWKS cache.
    pub fn jwks(&self) -> &JwksCache {
        &self.jwks
    }

    /// Verifies one session token with expiry classification.
    ///
    /// Richer than the port verdict: the handshake decision in the web
    /// adapter needs expiry distinguished from absence and invalidity.
    pub async fn verify_detailed(
        &self,
        token: &ocp_console_usecases::SessionToken,
    ) -> Result<verify::VerifyOutcome, ocp_console_usecases::ConsoleError> {
        verify::verify_token(&self.jwks, token.expose(), &self.config).await
    }
}

impl ocp_console_usecases::SessionVerifier for ClerkClient {
    async fn verify(
        &self,
        token: &ocp_console_usecases::SessionToken,
    ) -> Result<SessionVerdict, ocp_console_usecases::ConsoleError> {
        match self.verify_detailed(token).await? {
            verify::VerifyOutcome::Valid(identity) => Ok(SessionVerdict::Valid(identity)),
            verify::VerifyOutcome::Expired => Ok(SessionVerdict::Expired),
            verify::VerifyOutcome::Invalid => Ok(SessionVerdict::Invalid),
        }
    }

    async fn resolve_handshake(
        &self,
        token: &str,
    ) -> Result<Vec<String>, ocp_console_usecases::ConsoleError> {
        verify::verify_handshake_token(&self.jwks, token).await
    }
}

/// Resolves the local role from bootstrap config and the Clerk org role.
///
/// `docs/specs/console/01-identity.md` users-and-roles rule 2: a user whose
/// verified email matches bootstrap config becomes admin regardless of Clerk
/// role state. The organization role `admin` also grants the admin role.
pub fn resolve_role(
    email: &str,
    org_role: Option<&str>,
    bootstrap_admin_emails: &[String],
) -> ocp_kernel_accounts::Role {
    use ocp_kernel_accounts::Role;
    if bootstrap_admin_emails
        .iter()
        .any(|bootstrap| bootstrap.eq_ignore_ascii_case(email))
    {
        return Role::Admin;
    }
    if org_role == Some("admin") {
        return Role::Admin;
    }
    Role::Member
}

/// Builds the session cookie extraction result for middleware.
pub(crate) fn identity_from_claims(
    claims: &verify::Claims,
    bootstrap_admin_emails: &[String],
) -> Option<ConsoleIdentity> {
    let email = claims.email.as_deref().unwrap_or("");
    let role = resolve_role(email, claims.org_role.as_deref(), bootstrap_admin_emails);
    Some(
        ConsoleIdentity::new(
            ocp_kernel_accounts::UserId::new(claims.sub.clone()),
            role,
            claims.sid.clone(),
        )
        .with_email(claims.email.clone())
        .with_org_role(claims.org_role.clone()),
    )
}
