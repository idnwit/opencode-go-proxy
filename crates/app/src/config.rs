//! Static process configuration loading and validation.
//!
//! Configuration is environment-driven. Secrets enter only through validated
//! redacting wrappers; parse failures carry static public details and never
//! echo input values.

mod auth;
mod env_vars;
mod parse;

use std::fmt;

use ocp_console_web::WebConfig;
use ocp_edge_http::HttpConfig;
use ocp_upstream_opencode_go::OpenCodeGoConfig;

use crate::AppError;
use crate::env::{optional, parse_bool, required_list};
use crate::validate::{valid_bind, valid_public_url, valid_service_url, valid_upstream_key};

pub use env_vars::*;

pub use auth::ConsoleAuth;
pub(crate) use auth::{copy_clerk_config, copy_dev_config, parse_console_auth};
pub(crate) use parse::{
    apply_edge_public_url, collect, copy_upstream_config, copy_web_config, parse_database_url,
    parse_optional_upstream_keys, parse_service_token,
};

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

/// Static configuration of the single-process dev/test composition.
pub struct AppConfig {
    edge_http: HttpConfig,
    console_web: WebConfig,
    upstream: OpenCodeGoConfig,
    auth: ConsoleAuth,
    upstream_keys: SecretValues,
    inject_include_usage: bool,
}

impl AppConfig {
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
        let vars = collect(pairs);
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
        if upstream_keys.iter().any(|key| !valid_upstream_key(key)) {
            return Err(AppError::Config("malformed upstream key"));
        }

        let edge_http = HttpConfig::new(edge_bind)
            .map_err(|_| AppError::Config("invalid edge bind address"))?;
        let base_web = WebConfig::new(console_bind, public_base)
            .map_err(|_| AppError::Config("invalid console configuration"))?;
        let (console_web, auth) = parse_console_auth(&vars, base_web)?;
        let console_web = apply_edge_public_url(&vars, console_web)?;
        let upstream = OpenCodeGoConfig::new(upstream_base, user_agent)
            .map_err(|_| AppError::Config("invalid upstream configuration"))?;
        Ok(Self {
            edge_http,
            console_web,
            upstream,
            auth,
            upstream_keys: SecretValues::new(upstream_keys),
            inject_include_usage: inject,
        })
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
    pub(crate) fn upstream(&self) -> &OpenCodeGoConfig {
        &self.upstream
    }
    /// Returns console identity configuration.
    pub fn auth(&self) -> &ConsoleAuth {
        &self.auth
    }
    /// Returns whether Chat Completions usage injection is enabled.
    pub fn inject_include_usage(&self) -> bool {
        self.inject_include_usage
    }

    pub(crate) fn upstream_keys(&self) -> &[String] {
        self.upstream_keys.values()
    }
}

impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("AppConfig");
        debug
            .field("edge_bind", &self.edge_http.bind())
            .field("console_bind", &self.console_web.bind())
            .field("public_base_url", &self.console_web.public_base_url())
            .field("upstream_base_url", &self.upstream.base_url())
            .field("user_agent", &self.upstream.user_agent())
            .field("upstream_keys", &self.upstream_keys)
            .field("inject_include_usage", &self.inject_include_usage);
        match &self.auth {
            ConsoleAuth::Clerk(clerk) => {
                debug
                    .field("auth_mode", &"clerk")
                    .field("clerk_frontend_api", &clerk.frontend_api())
                    .field("clerk_backend_api", &clerk.backend_api())
                    .field("bootstrap_admin_emails", &clerk.bootstrap_admin_emails());
            }
            ConsoleAuth::Dev(dev) => {
                debug
                    .field("auth_mode", &"dev")
                    .field("dev_auth_email", &dev.email())
                    .field("bootstrap_admin_emails", &dev.bootstrap_admin_emails());
            }
        }
        debug.finish()
    }
}
