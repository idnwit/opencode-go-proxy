//! Static process configuration loading and validation.
//!
//! Configuration is environment-driven. Secrets enter only through validated
//! redacting wrappers; parse failures carry static public details and never
//! echo input values.

use std::collections::HashMap;
use std::fmt;

use ocp_console_clerk::{ClerkConfig, ClerkSecret, DevAuthConfig};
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
/// Dev-mode console sign-in email; skips Clerk verification entirely.
///
/// `docs/specs/console/01-identity.md` dev-mode rules: non-production only,
/// never combined with real Clerk config.
pub const ENV_DEV_AUTH_EMAIL: &str = "OCP_DEV_AUTH_EMAIL";
/// Account service base URL of the three-service composition; presence
/// selects remote mode (`docs/specs/core/06-account-service.md`).
pub const ENV_ACCOUNT_SERVICE_URL: &str = "OCP_ACCOUNT_SERVICE_URL";
/// Legacy single static bearer service token for local development;
/// backward-compatible fallback when pair-specific tokens are absent.
pub const ENV_SERVICE_TOKEN: &str = "OCP_SERVICE_TOKEN";
/// Static bearer token of the proxy/account service pair.
pub const ENV_SERVICE_TOKEN_PROXY: &str = "OCP_SERVICE_TOKEN_PROXY";
/// Static bearer token of the console/account service pair.
pub const ENV_SERVICE_TOKEN_CONSOLE: &str = "OCP_SERVICE_TOKEN_CONSOLE";
/// Pool-sync polling interval in seconds; defaults to 10 per the spec.
pub const ENV_POOL_SYNC_INTERVAL_SECS: &str = "OCP_POOL_SYNC_INTERVAL_SECS";

/// Default pool-sync interval in seconds; `docs/specs/core/06-account-service.md`
/// pool-sync rule 1 — pool changes propagate within one interval.
pub const DEFAULT_POOL_SYNC_INTERVAL_SECS: u64 = 10;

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

/// Remote-mode configuration of the account service pair.
///
/// Presence selects the three-service composition: validation, usage
/// reporting, and pool state cross `/internal/` instead of touching storage.
pub struct AccountServiceConfig {
    url: String,
    token: ocp_internal_api::ServiceToken,
    sync_interval_secs: u64,
}

impl AccountServiceConfig {
    /// Creates validated remote-mode configuration.
    pub fn new(
        url: String,
        token: ocp_internal_api::ServiceToken,
        sync_interval_secs: u64,
    ) -> Self {
        Self {
            url,
            token,
            sync_interval_secs,
        }
    }

    /// Returns the account service base URL.
    pub fn url(&self) -> &str {
        &self.url
    }
    /// Returns the inter-service bearer token.
    pub fn token(&self) -> &ocp_internal_api::ServiceToken {
        &self.token
    }
    /// Returns the pool-sync interval in seconds.
    pub fn sync_interval_secs(&self) -> u64 {
        self.sync_interval_secs
    }
}

impl fmt::Debug for AccountServiceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountServiceConfig")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .field("sync_interval_secs", &self.sync_interval_secs)
            .finish()
    }
}

/// Static application configuration owned by the composition root.
pub struct AppConfig {
    edge_http: HttpConfig,
    console_web: WebConfig,
    upstream: OpenCodeGoConfig,
    auth: ConsoleAuth,
    upstream_keys: SecretValues,
    admin_keys: SecretValues,
    inject_include_usage: bool,
    account_service: Option<AccountServiceConfig>,
}

impl AppConfig {
    /// Creates application configuration from already validated subsystem configuration.
    ///
    /// The constructor still validates the critical secret lists so an
    /// `AppConfig` cannot represent a fail-open proxy without upstream or
    /// machine-admin credentials.
    // Allow reason: the constructor mirrors the flat static-configuration
    // surface; each parameter is independent operator input.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        edge_http: HttpConfig,
        console_web: WebConfig,
        upstream: OpenCodeGoConfig,
        auth: ConsoleAuth,
        upstream_keys: Vec<String>,
        admin_keys: Vec<String>,
        inject_include_usage: bool,
        account_service: Option<AccountServiceConfig>,
    ) -> Result<Self, AppError> {
        // Remote mode draws key material from pool sync, so configured
        // upstream keys are only required in the in-process composition.
        if account_service.is_none() && upstream_keys.is_empty() {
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
            auth,
            upstream_keys: SecretValues::new(upstream_keys),
            admin_keys: SecretValues::new(admin_keys),
            inject_include_usage,
            account_service,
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

        let account_service = parse_account_service(&vars)?;
        // Remote mode receives key material through pool sync; configured
        // upstream keys are an in-process-only input there.
        let upstream_keys = if account_service.is_some() {
            vars.get(ENV_UPSTREAM_KEYS)
                .map(|raw| {
                    raw.split(',')
                        .map(|part| part.trim().to_owned())
                        .filter(|part| !part.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        } else {
            required_list(&vars, ENV_UPSTREAM_KEYS, "missing upstream keys")?
        };
        let admin_keys = required_list(&vars, ENV_ADMIN_KEYS, "missing admin keys")?;
        let admin_emails = required_list(
            &vars,
            ENV_BOOTSTRAP_ADMIN_EMAILS,
            "missing bootstrap admin emails",
        )?;

        let edge_http = HttpConfig::new(edge_bind)
            .map_err(|_| AppError::Config("invalid edge bind address"))?;
        let base_web = WebConfig::new(console_bind, public_base)
            .map_err(|_| AppError::Config("invalid console configuration"))?;
        let upstream = OpenCodeGoConfig::new(upstream_base, user_agent)
            .map_err(|_| AppError::Config("invalid upstream configuration"))?;

        // `docs/specs/console/01-identity.md` dev-mode rules 2 and 3: dev
        // auth never activates silently (the email must be non-empty and
        // well-formed) and never combines with real Clerk config — both
        // present is a config error and the process fails closed.
        let dev_email = vars
            .get(ENV_DEV_AUTH_EMAIL)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let clerk_present = [
            ENV_CLERK_FRONTEND_API,
            ENV_CLERK_BACKEND_API,
            ENV_CLERK_SECRET_KEY,
            ENV_CLERK_SIGN_IN_URL,
        ]
        .iter()
        .any(|key| vars.get(*key).is_some_and(|value| !value.trim().is_empty()));

        let (console_web, auth) = match (dev_email, clerk_present) {
            (Some(_), true) => {
                return Err(AppError::Config("dev auth conflicts with clerk config"));
            }
            (Some(email), false) => {
                let dev = DevAuthConfig::new(email, admin_emails).map_err(|error| match error {
                    ocp_console_clerk::DevAuthConfigError::InvalidEmail => {
                        AppError::Config("invalid dev auth email")
                    }
                    ocp_console_clerk::DevAuthConfigError::MissingBootstrapAdmin => {
                        AppError::Config("missing bootstrap admin emails")
                    }
                })?;
                (base_web.with_dev_auth(), ConsoleAuth::Dev(dev))
            }
            (None, _) => {
                let frontend_api =
                    required(&vars, ENV_CLERK_FRONTEND_API, "missing clerk frontend api")?;
                let backend_api =
                    required(&vars, ENV_CLERK_BACKEND_API, "missing clerk backend api")?;
                let clerk_secret = required(&vars, ENV_CLERK_SECRET_KEY, "missing clerk secret")?;
                let sign_in_url =
                    required(&vars, ENV_CLERK_SIGN_IN_URL, "missing clerk sign-in url")?;
                if !valid_service_url(&frontend_api) || !valid_service_url(&backend_api) {
                    return Err(AppError::Config("invalid clerk api url"));
                }
                if !valid_sign_in_url(&sign_in_url) {
                    return Err(AppError::Config("invalid clerk sign-in url"));
                }
                let console_web = base_web.with_clerk(&frontend_api, &sign_in_url);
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
                (console_web, ConsoleAuth::Clerk(clerk))
            }
        };
        Self::new(
            edge_http,
            console_web,
            upstream,
            auth,
            upstream_keys,
            admin_keys,
            inject,
            account_service,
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
    /// Returns console identity configuration.
    pub fn auth(&self) -> &ConsoleAuth {
        &self.auth
    }
    /// Returns whether Chat Completions usage injection is enabled.
    pub fn inject_include_usage(&self) -> bool {
        self.inject_include_usage
    }

    /// Returns remote-mode account service configuration when present.
    ///
    /// Presence selects the three-service composition per
    /// `docs/specs/core/06-account-service.md`; absence keeps the
    /// single-binary in-process composition.
    pub fn account_service(&self) -> Option<&AccountServiceConfig> {
        self.account_service.as_ref()
    }

    pub(crate) fn upstream_keys(&self) -> &[String] {
        self.upstream_keys.values()
    }

    pub(crate) fn admin_keys(&self) -> &[String] {
        self.admin_keys.values()
    }
}

/// Resolves one pair-specific token with the legacy development fallback.
///
/// The fallback preserves the original single-process/split-development
/// configuration shape. Production deployment documentation and the spec use
/// the pair-specific variables; no service prefers the legacy value over a
/// pair-specific one.
pub(crate) fn service_token_input(
    vars: &HashMap<String, String>,
    pair_specific: &str,
) -> Option<String> {
    vars.get(pair_specific)
        .or_else(|| vars.get(ENV_SERVICE_TOKEN))
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// Parses the remote-mode pair: both present or both absent, never mixed.
///
/// `docs/specs/core/06-account-service.md` inter-service authentication:
/// the token meets the 32-character minimum (enforced by `ServiceToken`),
/// and the URL is HTTPS or loopback — plaintext inter-service traffic over a
/// network is a config error and boot fails closed.
fn parse_account_service(
    vars: &HashMap<String, String>,
) -> Result<Option<AccountServiceConfig>, AppError> {
    let url = vars
        .get(ENV_ACCOUNT_SERVICE_URL)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let token = service_token_input(vars, ENV_SERVICE_TOKEN_PROXY);
    let (url, token) = match (url, token) {
        (None, None) => return Ok(None),
        (Some(_), None) => return Err(AppError::Config("missing service token")),
        (None, Some(_)) => return Err(AppError::Config("missing account service url")),
        (Some(url), Some(token)) => (url, token),
    };
    if !valid_service_url(&url) {
        return Err(AppError::Config("invalid account service url"));
    }
    let token = ocp_internal_api::ServiceToken::new(token)
        .map_err(|_| AppError::Config("service token too short"))?;
    let interval = match vars.get(ENV_POOL_SYNC_INTERVAL_SECS) {
        Some(raw) => raw
            .trim()
            .parse::<u64>()
            .ok()
            .filter(|value| *value >= 1)
            .ok_or(AppError::Config("invalid pool sync interval"))?,
        None => DEFAULT_POOL_SYNC_INTERVAL_SECS,
    };
    Ok(Some(AccountServiceConfig::new(url, token, interval)))
}

impl fmt::Debug for AppConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = f.debug_struct("AppConfig");
        debug
            .field("edge_bind", &self.edge_http.bind())
            .field("console_bind", &self.console_web.bind())
            .field("public_base_url", &self.console_web.public_base_url())
            .field("upstream_base_url", &self.upstream.base_url())
            .field("user_agent", &self.upstream.user_agent());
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
        debug.field(
            "account_service_mode",
            if self.account_service.is_some() {
                &"remote"
            } else {
                &"in-process"
            },
        );
        debug
            .field("upstream_keys", &self.upstream_keys)
            .field("admin_keys", &self.admin_keys)
            .field("inject_include_usage", &self.inject_include_usage)
            .finish()
    }
}
