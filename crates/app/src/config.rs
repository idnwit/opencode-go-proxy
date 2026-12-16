//! Static process configuration loading and validation.
//!
//! Configuration is environment-driven. Secrets enter only through validated
//! redacting wrappers; parse failures carry static public details and never
//! echo input values.

use std::collections::HashMap;
use std::fmt;

use ocp_console_clerk::{ClerkConfig, ClerkSecret};
use ocp_console_web::WebConfig;
use ocp_edge_http::HttpConfig;
use ocp_upstream_opencode_go::OpenCodeGoConfig;

use crate::AppError;
use crate::env::{optional, parse_bool, required, required_list};
use crate::validate::{
    valid_bind, valid_public_url, valid_service_url, valid_sign_in_url, valid_upstream_key,
};

/// Inference and machine-admin listener address.
pub const ENV_EDGE_BIND: &str = "OCP_EDGE_BIND";
/// Server-rendered console listener address.
pub const ENV_CONSOLE_BIND: &str = "OCP_CONSOLE_BIND";
/// Public console origin used in Clerk redirect URLs.
pub const ENV_PUBLIC_BASE_URL: &str = "OCP_PUBLIC_BASE_URL";
/// Full opencode-go service base URL.
pub const ENV_UPSTREAM_BASE_URL: &str = "OCP_UPSTREAM_BASE_URL";
/// Comma-separated opencode-go upstream key material.
pub const ENV_UPSTREAM_KEYS: &str = "OCP_UPSTREAM_KEYS";
/// Comma-separated static machine-admin bearer keys.
pub const ENV_ADMIN_KEYS: &str = "OCP_ADMIN_KEYS";
/// Clerk frontend API base URL; JWKS is derived below it.
pub const ENV_CLERK_FRONTEND_API: &str = "OCP_CLERK_FRONTEND_API";
/// Clerk backend API base URL.
pub const ENV_CLERK_BACKEND_API: &str = "OCP_CLERK_BACKEND_API";
/// Clerk backend secret key.
pub const ENV_CLERK_SECRET_KEY: &str = "OCP_CLERK_SECRET_KEY";
/// Comma-separated emails receiving the bootstrap admin role.
pub const ENV_BOOTSTRAP_ADMIN_EMAILS: &str = "OCP_BOOTSTRAP_ADMIN_EMAILS";
/// Clerk-hosted sign-in URL linked from the local splash page.
pub const ENV_CLERK_SIGN_IN_URL: &str = "OCP_CLERK_SIGN_IN_URL";
/// Proxy user-agent prefix sent upstream.
pub const ENV_USER_AGENT: &str = "OCP_USER_AGENT";
/// Whether to inject `stream_options.include_usage` when absent.
pub const ENV_INJECT_INCLUDE_USAGE: &str = "OCP_INJECT_INCLUDE_USAGE";

/// Minimum static admin key length in bytes.
///
/// `docs/specs/core/05-admin-api.md` authentication rule 2.
pub const MIN_ADMIN_KEY_LEN: usize = 16;

const DEFAULT_EDGE_BIND: &str = "127.0.0.1:8080";
const DEFAULT_CONSOLE_BIND: &str = "127.0.0.1:8081";
const DEFAULT_PUBLIC_BASE_URL: &str = "http://127.0.0.1:8081";
const DEFAULT_UPSTREAM_BASE_URL: &str = "https://opencode.ai/inference/go";
const DEFAULT_USER_AGENT: &str = "opencode-go-proxy/0.1";

/// Redacting container for secret configuration values.
pub(crate) struct SecretValues {
    values: Vec<String>,
}

impl SecretValues {
    fn new(values: Vec<String>) -> Self {
        Self { values }
    }

    pub(crate) fn values(&self) -> &[String] {
        &self.values
    }
}

impl fmt::Debug for SecretValues {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretValues(<redacted>, len={})", self.values.len())
    }
}

/// Static application configuration owned by the composition root.
pub struct AppConfig {
    edge_http: HttpConfig,
    console_web: WebConfig,
    upstream: OpenCodeGoConfig,
    clerk: ClerkConfig,
    upstream_keys: SecretValues,
    admin_keys: SecretValues,
    inject_include_usage: bool,
}

impl AppConfig {
    /// Creates application configuration from already validated subsystem configuration.
    ///
    /// The constructor still validates the critical secret lists so an
    /// `AppConfig` cannot represent a fail-open proxy without upstream or
    /// machine-admin credentials.
    pub fn new(
        edge_http: HttpConfig,
        console_web: WebConfig,
        upstream: OpenCodeGoConfig,
        clerk: ClerkConfig,
        upstream_keys: Vec<String>,
        admin_keys: Vec<String>,
        inject_include_usage: bool,
    ) -> Result<Self, AppError> {
        if upstream_keys.is_empty() {
            return Err(AppError::Config("missing upstream keys"));
        }
        if upstream_keys.iter().any(|key| !valid_upstream_key(key)) {
            return Err(AppError::Config("malformed upstream key"));
        }
        if admin_keys.is_empty() || admin_keys.iter().any(|key| key.trim().is_empty()) {
            return Err(AppError::Config("missing admin keys"));
        }
        // `docs/specs/core/05-admin-api.md` authentication rule 2: static
        // admin keys are at least 16 characters; fail closed at boot.
        if admin_keys.iter().any(|key| key.len() < MIN_ADMIN_KEY_LEN) {
            return Err(AppError::Config("admin key too short"));
        }
        Ok(Self {
            edge_http,
            console_web,
            upstream,
            clerk,
            upstream_keys: SecretValues::new(upstream_keys),
            admin_keys: SecretValues::new(admin_keys),
            inject_include_usage,
        })
    }

    /// Loads and validates process configuration from the environment.
    pub fn from_env() -> Result<Self, AppError> {
        let pairs = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)));
        Self::from_pairs(pairs)
    }

    /// Loads configuration from caller-supplied key/value pairs.
    ///
    /// This is public so embedders and integration tests can exercise exactly
    /// the same validation path as process environment loading without
    /// mutating process-global state.
    pub fn from_pairs<I, K, V>(pairs: I) -> Result<Self, AppError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let vars: HashMap<String, String> = pairs
            .into_iter()
            .map(|(key, value)| (key.as_ref().to_owned(), value.as_ref().to_owned()))
            .collect();
        let edge_bind = optional(&vars, ENV_EDGE_BIND, DEFAULT_EDGE_BIND);
        let console_bind = optional(&vars, ENV_CONSOLE_BIND, DEFAULT_CONSOLE_BIND);
        let public_base = optional(&vars, ENV_PUBLIC_BASE_URL, DEFAULT_PUBLIC_BASE_URL);
        let upstream_base = optional(&vars, ENV_UPSTREAM_BASE_URL, DEFAULT_UPSTREAM_BASE_URL);
        let user_agent = optional(&vars, ENV_USER_AGENT, DEFAULT_USER_AGENT);
        let inject = parse_bool(vars.get(ENV_INJECT_INCLUDE_USAGE).map(String::as_str), true)?;

        if !valid_bind(&edge_bind) || !valid_bind(&console_bind) {
            return Err(AppError::Config("invalid bind address"));
        }
        if !valid_public_url(&public_base) {
            return Err(AppError::Config("invalid public base url"));
        }
        if !valid_service_url(&upstream_base) {
            return Err(AppError::Config("invalid upstream base url"));
        }

        let upstream_keys = required_list(&vars, ENV_UPSTREAM_KEYS, "missing upstream keys")?;
        let admin_keys = required_list(&vars, ENV_ADMIN_KEYS, "missing admin keys")?;
        let frontend_api = required(&vars, ENV_CLERK_FRONTEND_API, "missing clerk frontend api")?;
        let backend_api = required(&vars, ENV_CLERK_BACKEND_API, "missing clerk backend api")?;
        let clerk_secret = required(&vars, ENV_CLERK_SECRET_KEY, "missing clerk secret")?;
        let admin_emails = required_list(
            &vars,
            ENV_BOOTSTRAP_ADMIN_EMAILS,
            "missing bootstrap admin emails",
        )?;
        let sign_in_url = required(&vars, ENV_CLERK_SIGN_IN_URL, "missing clerk sign-in url")?;

        if !valid_service_url(&frontend_api) || !valid_service_url(&backend_api) {
            return Err(AppError::Config("invalid clerk api url"));
        }
        if !valid_sign_in_url(&sign_in_url) {
            return Err(AppError::Config("invalid clerk sign-in url"));
        }

        let edge_http = HttpConfig::new(edge_bind)
            .map_err(|_| AppError::Config("invalid edge bind address"))?;
        let console_web = WebConfig::new(console_bind, public_base)
            .map_err(|_| AppError::Config("invalid console configuration"))?
            .with_clerk(&frontend_api, &sign_in_url);
        let upstream = OpenCodeGoConfig::new(upstream_base, user_agent)
            .map_err(|_| AppError::Config("invalid upstream configuration"))?;
        let clerk = ClerkConfig::new(
            frontend_api,
            backend_api,
            ClerkSecret::new(clerk_secret),
            admin_emails,
        )
        .map_err(|error| match error {
            ocp_console_clerk::ClerkConfigError::InvalidUrl => {
                AppError::Config("invalid clerk api url")
            }
            ocp_console_clerk::ClerkConfigError::MissingBootstrapAdmin => {
                AppError::Config("missing bootstrap admin emails")
            }
        })?;
        Self::new(
            edge_http,
            console_web,
            upstream,
            clerk,
            upstream_keys,
            admin_keys,
            inject,
        )
    }

    /// Returns edge HTTP configuration.
    pub fn edge_http(&self) -> &HttpConfig {
        &self.edge_http
    }
    /// Returns console HTTP configuration.
    pub fn console_web(&self) -> &WebConfig {
        &self.console_web
    }
    /// Returns upstream adapter configuration.
    pub fn upstream(&self) -> &OpenCodeGoConfig {
        &self.upstream
    }
    /// Returns Clerk adapter configuration.
    pub fn clerk(&self) -> &ClerkConfig {
        &self.clerk
    }
    /// Returns whether Chat Completions usage injection is enabled.
    pub fn inject_include_usage(&self) -> bool {
        self.inject_include_usage
    }

    pub(crate) fn upstream_keys(&self) -> &[String] {
        self.upstream_keys.values()
    }

    pub(crate) fn admin_keys(&self) -> &[String] {
        self.admin_keys.values()
    }
}

impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppConfig")
            .field("edge_bind", &self.edge_http.bind())
            .field("console_bind", &self.console_web.bind())
            .field("public_base_url", &self.console_web.public_base_url())
            .field("upstream_base_url", &self.upstream.base_url())
            .field("user_agent", &self.upstream.user_agent())
            .field("clerk_frontend_api", &self.clerk.frontend_api())
            .field("clerk_backend_api", &self.clerk.backend_api())
            .field(
                "bootstrap_admin_emails",
                &self.clerk.bootstrap_admin_emails(),
            )
            .field("upstream_keys", &self.upstream_keys)
            .field("admin_keys", &self.admin_keys)
            .field("inject_include_usage", &self.inject_include_usage)
            .finish()
    }
}
