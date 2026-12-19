//! Static process configuration loading and validation.
//!
//! Configuration is environment-driven. Secrets enter only through validated
//! redacting wrappers; parse failures carry static public details and never
//! echo input values.

use std::collections::HashMap;
use std::fmt;
use std::path::Path;

use ocp_console_clerk::{
    ClerkConfig, ClerkSecret, DevAuthConfig, PublishableKey, derive_sign_in_url,
    parse_secret_key_env,
};
use ocp_console_web::WebConfig;
use ocp_edge_http::HttpConfig;
use ocp_internal_api::ServiceToken;
use ocp_upstream_opencode_go::OpenCodeGoConfig;

use crate::AppError;
use crate::env::{optional, parse_bool, required, required_list};
use crate::validate::{
    valid_bind, valid_public_url, valid_service_url, valid_sign_in_url, valid_upstream_key,
};

mod env_vars;
pub use env_vars::*;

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

/// Console identity configuration: real Clerk verification or dev-mode.
///
/// `docs/specs/console/01-identity.md` dev-mode rule 3: the two modes never
/// combine; the configuration loader fails closed when both are present.
pub enum ConsoleAuth {
    /// Production sign-in through Clerk-hosted pages and JWKS verification.
    Clerk(ClerkConfig),
    /// Non-production dev-mode sign-in for local development and e2e tests.
    Dev(DevAuthConfig),
}

impl ConsoleAuth {
    /// Returns the bootstrap admin emails applied at member provisioning.
    pub(crate) fn bootstrap_admin_emails(&self) -> &[String] {
        match self {
            Self::Clerk(clerk) => clerk.bootstrap_admin_emails(),
            Self::Dev(dev) => dev.bootstrap_admin_emails(),
        }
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

pub(crate) fn collect<I, K, V>(pairs: I) -> HashMap<String, String>
where
    I: IntoIterator<Item = (K, V)>,
    K: AsRef<str>,
    V: AsRef<str>,
{
    pairs
        .into_iter()
        .map(|(key, value)| (key.as_ref().to_owned(), value.as_ref().to_owned()))
        .collect()
}

/// Selects and validates the console identity mode.
///
/// `docs/specs/console/01-identity.md` dev-mode rules 2 and 3: dev auth never
/// activates silently and never combines with real Clerk config. In dev mode
/// an unset bootstrap admin list defaults to the dev email; Clerk mode
/// requires `OCP_CLERK_PUBLISHABLE_KEY` (or `OCP_CLERK_FRONTEND_API`),
/// `OCP_CLERK_SECRET_KEY`, and at least one bootstrap admin.
pub(crate) fn parse_console_auth(
    vars: &HashMap<String, String>,
    base_web: WebConfig,
) -> Result<(WebConfig, ConsoleAuth), AppError> {
    let dev_email = vars
        .get(ENV_DEV_AUTH_EMAIL)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let clerk_present = [
        ENV_CLERK_PUBLISHABLE_KEY,
        ENV_CLERK_FRONTEND_API,
        ENV_CLERK_BACKEND_API,
        ENV_CLERK_SECRET_KEY,
        ENV_CLERK_SIGN_IN_URL,
    ]
    .iter()
    .any(|key| vars.get(*key).is_some_and(|value| !value.trim().is_empty()));

    match (dev_email, clerk_present) {
        (Some(_), true) => Err(AppError::Config("dev auth conflicts with clerk config")),
        (Some(email), false) => parse_dev_auth(vars, base_web, email),
        (None, _) => parse_clerk_auth(vars, base_web),
    }
}

fn parse_dev_auth(
    vars: &HashMap<String, String>,
    base_web: WebConfig,
    email: String,
) -> Result<(WebConfig, ConsoleAuth), AppError> {
    let admins = optional_list(
        vars,
        ENV_BOOTSTRAP_ADMIN_EMAILS,
        "missing bootstrap admin emails",
    )?
    .unwrap_or_else(|| vec![email.clone()]);
    let dev = DevAuthConfig::new(email, admins).map_err(|error| match error {
        ocp_console_clerk::DevAuthConfigError::InvalidEmail => {
            AppError::Config("invalid dev auth email")
        }
        ocp_console_clerk::DevAuthConfigError::MissingBootstrapAdmin => {
            AppError::Config("missing bootstrap admin emails")
        }
    })?;
    Ok((base_web.with_dev_auth(), ConsoleAuth::Dev(dev)))
}

fn trimmed_optional(vars: &HashMap<String, String>, key: &str) -> Option<String> {
    vars.get(key)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn parse_clerk_auth(
    vars: &HashMap<String, String>,
    base_web: WebConfig,
) -> Result<(WebConfig, ConsoleAuth), AppError> {
    let publishable_key = parse_publishable_key(vars)?;
    let frontend_api = resolve_frontend_api(vars, publishable_key.as_ref())?;
    let clerk_secret = required(vars, ENV_CLERK_SECRET_KEY, "missing clerk secret")?;
    check_key_env_match(publishable_key.as_ref(), &clerk_secret)?;

    let backend_api = optional(vars, ENV_CLERK_BACKEND_API, DEFAULT_CLERK_BACKEND_API);
    if !valid_service_url(&frontend_api) || !valid_service_url(&backend_api) {
        return Err(AppError::Config("invalid clerk api url"));
    }

    let sign_in_url = resolve_sign_in_url(vars, &frontend_api, &base_web)?;
    let clerk = build_clerk_config(vars, &frontend_api, backend_api, clerk_secret)?;
    Ok((
        base_web.with_clerk(&frontend_api, &sign_in_url),
        ConsoleAuth::Clerk(clerk),
    ))
}

/// Parses the optional publishable key, rejecting malformed values.
fn parse_publishable_key(
    vars: &HashMap<String, String>,
) -> Result<Option<PublishableKey>, AppError> {
    trimmed_optional(vars, ENV_CLERK_PUBLISHABLE_KEY)
        .map(|raw| {
            PublishableKey::parse(&raw)
                .map_err(|_| AppError::Config("invalid clerk publishable key"))
        })
        .transpose()
}

/// Resolves the clerk frontend API URL: the explicit override wins, then the
/// publishable key's encoded host.
fn resolve_frontend_api(
    vars: &HashMap<String, String>,
    publishable_key: Option<&PublishableKey>,
) -> Result<String, AppError> {
    match (
        trimmed_optional(vars, ENV_CLERK_FRONTEND_API),
        publishable_key,
    ) {
        (Some(override_url), _) => Ok(override_url),
        (None, Some(pk)) => Ok(pk.frontend_api_url()),
        (None, None) => Err(AppError::Config("missing clerk publishable key")),
    }
}

/// Validates the secret key shape and its environment match against the
/// publishable key.
fn check_key_env_match(
    publishable_key: Option<&PublishableKey>,
    clerk_secret: &str,
) -> Result<(), AppError> {
    let secret_env =
        parse_secret_key_env(clerk_secret).ok_or(AppError::Config("invalid clerk secret"))?;
    if let Some(pk) = publishable_key
        && pk.env() != secret_env
    {
        return Err(AppError::Config("clerk key environment mismatch"));
    }
    Ok(())
}

/// Resolves the sign-in URL: the explicit override wins, then derivation
/// from the frontend API and the console public base URL.
fn resolve_sign_in_url(
    vars: &HashMap<String, String>,
    frontend_api: &str,
    base_web: &WebConfig,
) -> Result<String, AppError> {
    let sign_in_url = match trimmed_optional(vars, ENV_CLERK_SIGN_IN_URL) {
        Some(url) => url,
        None => derive_sign_in_url(frontend_api, base_web.public_base_url())
            .ok_or(AppError::Config("missing clerk sign-in url"))?,
    };
    if !valid_sign_in_url(&sign_in_url) {
        return Err(AppError::Config("invalid clerk sign-in url"));
    }
    Ok(sign_in_url)
}

/// Builds the validated clerk client configuration.
fn build_clerk_config(
    vars: &HashMap<String, String>,
    frontend_api: &str,
    backend_api: String,
    clerk_secret: String,
) -> Result<ClerkConfig, AppError> {
    let admins = required_list(
        vars,
        ENV_BOOTSTRAP_ADMIN_EMAILS,
        "missing bootstrap admin emails",
    )?;
    ClerkConfig::new(
        frontend_api.to_owned(),
        backend_api,
        ClerkSecret::new(clerk_secret),
        admins,
    )
    .map_err(|error| match error {
        ocp_console_clerk::ClerkConfigError::InvalidUrl => {
            AppError::Config("invalid clerk api url")
        }
        ocp_console_clerk::ClerkConfigError::MissingBootstrapAdmin => {
            AppError::Config("missing bootstrap admin emails")
        }
    })
}

/// Parses an optional comma-separated list, rejecting empty entries.
pub(crate) fn optional_list(
    vars: &HashMap<String, String>,
    key: &str,
    detail: &'static str,
) -> Result<Option<Vec<String>>, AppError> {
    let Some(raw) = vars
        .get(key)
        .map(|value| value.trim())
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let values: Vec<String> = raw.split(',').map(|part| part.trim().to_owned()).collect();
    if values.iter().any(String::is_empty) {
        return Err(AppError::Config(detail));
    }
    Ok(Some(values))
}

/// Parses the required proxy service token (at least 32 characters).
pub(crate) fn parse_service_token(
    vars: &HashMap<String, String>,
) -> Result<ServiceToken, AppError> {
    let raw = required(vars, ENV_SERVICE_TOKEN_PROXY, "missing service token")?;
    ServiceToken::new(raw).map_err(|_| AppError::Config("service token too short"))
}

/// Parses the console service database URI (`OCP_DATABASE_URL`), falling back
/// to `OCP_ACCOUNT_DB_PATH` for backward-compatible SQLite file paths.
pub(crate) fn parse_database_url(vars: &HashMap<String, String>) -> Result<String, AppError> {
    if let Some(raw) = vars.get(ENV_DATABASE_URL) {
        return validate_database_url(raw.trim());
    }
    if let Some(raw) = vars.get(ENV_ACCOUNT_DB_PATH) {
        return legacy_sqlite_url(raw.trim());
    }
    Ok(DEFAULT_DATABASE_URL.to_owned())
}

/// Validates one `OCP_DATABASE_URL` value: a parseable dialect and never a
/// sqlite path pointing at a directory.
fn validate_database_url(trimmed: &str) -> Result<String, AppError> {
    if trimmed.is_empty() {
        return Err(AppError::Config("invalid database url"));
    }
    ocp_storage_sql::parse_dialect(trimmed)
        .map_err(|_| AppError::Config("invalid database url"))?;
    if ocp_storage_sql::sqlite_file_path(trimmed).is_some_and(|path| path.is_dir()) {
        return Err(AppError::Config("invalid database url"));
    }
    Ok(trimmed.to_owned())
}

/// Converts the legacy `OCP_ACCOUNT_DB_PATH` file path into a sqlite URL.
fn legacy_sqlite_url(trimmed: &str) -> Result<String, AppError> {
    if trimmed.is_empty() || Path::new(trimmed).is_dir() {
        return Err(AppError::Config("invalid account db path"));
    }
    Ok(format!("sqlite:{trimmed}"))
}

/// Parses optional boot-seeding upstream keys.
pub(crate) fn parse_optional_upstream_keys(
    vars: &HashMap<String, String>,
) -> Result<Vec<String>, AppError> {
    let keys =
        optional_list(vars, ENV_UPSTREAM_KEYS, "malformed upstream key")?.unwrap_or_default();
    if keys.iter().any(|key| !valid_upstream_key(key)) {
        return Err(AppError::Config("malformed upstream key"));
    }
    Ok(keys)
}

pub(crate) fn copy_upstream_config(
    source: &OpenCodeGoConfig,
) -> Result<OpenCodeGoConfig, AppError> {
    OpenCodeGoConfig::new(source.base_url().to_owned(), source.user_agent().to_owned())
        .map_err(|_| AppError::Config("invalid upstream configuration"))
}

pub(crate) fn copy_web_config(source: &WebConfig) -> Result<WebConfig, AppError> {
    WebConfig::new(
        source.bind().to_owned(),
        source.public_base_url().to_owned(),
    )
    .map_err(|_| AppError::Config("invalid console configuration"))
    .map(|config| {
        let config = config.with_clerk(source.clerk_frontend_api(), source.sign_in_url());
        let config = match source.edge_public_url() {
            Some(url) => config.with_edge_public_url(url),
            None => config,
        };
        if source.dev_auth() {
            config.with_dev_auth()
        } else {
            config
        }
    })
}

/// Applies the optional display-only edge URL to the console web config
/// (`docs/specs/console/07-integration-guide.md` rule 5). Present but
/// malformed values are config errors; absent means the guide renders its
/// placeholder.
pub(crate) fn apply_edge_public_url(
    vars: &HashMap<String, String>,
    web: WebConfig,
) -> Result<WebConfig, AppError> {
    let Some(url) = trimmed_optional(vars, ENV_EDGE_PUBLIC_URL) else {
        return Ok(web);
    };
    if !crate::validate::valid_public_url(&url) {
        return Err(AppError::Config("invalid edge public url"));
    }
    Ok(web.with_edge_public_url(&url))
}

pub(crate) fn copy_dev_config(source: &DevAuthConfig) -> Result<DevAuthConfig, AppError> {
    DevAuthConfig::new(
        source.email().to_owned(),
        source.bootstrap_admin_emails().to_vec(),
    )
    .map_err(|_| AppError::Config("invalid dev auth configuration"))
}

pub(crate) fn copy_clerk_config(source: &ClerkConfig) -> Result<ClerkConfig, AppError> {
    ClerkConfig::new(
        source.frontend_api().to_owned(),
        source.backend_api().to_owned(),
        ClerkSecret::new(source.secret().expose().to_owned()),
        source.bootstrap_admin_emails().to_vec(),
    )
    .map_err(|_| AppError::Config("invalid clerk configuration"))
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
