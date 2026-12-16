//! Composition root of the console binary: the thin server-rendered client.
//!
//! `docs/architecture/04-three-service.md` process topology rule 4: the
//! console holds no storage adapter; its ports are HTTP client adapters
//! against the account service. Identity verification stays local — Clerk
//! JWT verification and dev-mode are provider adapter concerns, not business
//! state — while every business read and mutation crosses
//! `/internal/console/` with the service token and the trusted member
//! header.

use std::collections::HashMap;

use axum::Router;
use ocp_console_clerk::{ClerkClient, ClerkConfig, ClerkSecret, DevAuth, DevAuthConfig};
use ocp_console_web::{WebConfig, console_router as build_console_router};

use crate::env::{optional, required};
use crate::thin_ops::thin_console_ops;
use crate::{AppError, ConsoleAuth};

/// Wired console pieces before serving.
pub struct ConsoleServices {
    router: Router,
    bind: String,
}

impl ConsoleServices {
    /// Returns the console router.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Returns the configured bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }
}

/// Static configuration of the console binary.
pub struct ConsoleBinConfig {
    web: WebConfig,
    auth: ConsoleAuth,
    account_url: String,
    service_token: ocp_internal_api::ServiceToken,
}

impl ConsoleBinConfig {
    /// Loads and validates configuration from caller-supplied pairs.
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
        let bind = optional(&vars, crate::config::ENV_CONSOLE_BIND, "127.0.0.1:8081");
        let public_base = optional(
            &vars,
            crate::config::ENV_PUBLIC_BASE_URL,
            "http://127.0.0.1:8081",
        );
        if !crate::validate::valid_bind(&bind) {
            return Err(AppError::Config("invalid console bind address"));
        }
        if !crate::validate::valid_public_url(&public_base) {
            return Err(AppError::Config("invalid public base url"));
        }
        let account_url = required(
            &vars,
            crate::config::ENV_ACCOUNT_SERVICE_URL,
            "missing account service url",
        )?;
        if !crate::validate::valid_service_url(&account_url) {
            return Err(AppError::Config("invalid account service url"));
        }
        let token_raw =
            crate::config::service_token_input(&vars, crate::config::ENV_SERVICE_TOKEN_CONSOLE)
                .ok_or(AppError::Config("missing service token"))?;
        let service_token = ocp_internal_api::ServiceToken::new(token_raw)
            .map_err(|_| AppError::Config("service token too short"))?;
        let base_web = WebConfig::new(bind, public_base)
            .map_err(|_| AppError::Config("invalid console configuration"))?;

        // Identity mode selection mirrors the single-process rules of
        // `config.rs`: dev auth never combines with real Clerk config.
        let dev_email = vars
            .get(crate::config::ENV_DEV_AUTH_EMAIL)
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let clerk_present = [
            crate::config::ENV_CLERK_FRONTEND_API,
            crate::config::ENV_CLERK_BACKEND_API,
            crate::config::ENV_CLERK_SECRET_KEY,
            crate::config::ENV_CLERK_SIGN_IN_URL,
        ]
        .iter()
        .any(|key| vars.get(*key).is_some_and(|value| !value.trim().is_empty()));
        let admin_emails = vars
            .get(crate::config::ENV_BOOTSTRAP_ADMIN_EMAILS)
            .map(|raw| {
                raw.split(',')
                    .map(|part| part.trim().to_owned())
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let (web, auth) = match (dev_email, clerk_present) {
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
                let frontend_api = required(
                    &vars,
                    crate::config::ENV_CLERK_FRONTEND_API,
                    "missing clerk frontend api",
                )?;
                let backend_api = required(
                    &vars,
                    crate::config::ENV_CLERK_BACKEND_API,
                    "missing clerk backend api",
                )?;
                let clerk_secret = required(
                    &vars,
                    crate::config::ENV_CLERK_SECRET_KEY,
                    "missing clerk secret",
                )?;
                let sign_in_url = required(
                    &vars,
                    crate::config::ENV_CLERK_SIGN_IN_URL,
                    "missing clerk sign-in url",
                )?;
                if !crate::validate::valid_service_url(&frontend_api)
                    || !crate::validate::valid_service_url(&backend_api)
                {
                    return Err(AppError::Config("invalid clerk api url"));
                }
                if !crate::validate::valid_sign_in_url(&sign_in_url) {
                    return Err(AppError::Config("invalid clerk sign-in url"));
                }
                let clerk = ClerkConfig::new(
                    frontend_api.clone(),
                    backend_api,
                    ClerkSecret::new(clerk_secret),
                    admin_emails,
                )
                .map_err(|_| AppError::Config("invalid clerk configuration"))?;
                (
                    base_web.with_clerk(&frontend_api, &sign_in_url),
                    ConsoleAuth::Clerk(clerk),
                )
            }
        };
        Ok(Self {
            web,
            auth,
            account_url,
            service_token,
        })
    }

    /// Loads configuration from the process environment.
    pub fn from_env() -> Result<Self, AppError> {
        let pairs = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)));
        Self::from_pairs(pairs)
    }

    /// Returns the console bind address.
    pub fn bind(&self) -> &str {
        self.web.bind()
    }
}

/// Identity-bundle construction shared by the two auth modes.
///
/// A macro for the same reason as the other erasure sites in this workspace:
/// `async fn` trait futures are not provably `Send` in generic code, so the
/// expansion happens where the verifier type is concrete.
macro_rules! thin_identity {
    ($verifier:expr) => {{
        let shared = ::std::sync::Arc::new($verifier);
        $crate::thin_ops::ThinIdentity {
            verify: {
                let shared = ::std::sync::Arc::clone(&shared);
                ::std::sync::Arc::new(move |token| {
                    let shared = ::std::sync::Arc::clone(&shared);
                    Box::pin(async move {
                        ::ocp_console_usecases::SessionVerifier::verify(&*shared, &token).await
                    })
                })
            },
            profile: {
                let shared = ::std::sync::Arc::clone(&shared);
                ::std::sync::Arc::new(move |subject| {
                    let shared = ::std::sync::Arc::clone(&shared);
                    Box::pin(async move {
                        ::ocp_console_usecases::IdentityDirectory::profile(&*shared, &subject).await
                    })
                })
            },
            revoke: {
                let shared = ::std::sync::Arc::clone(&shared);
                ::std::sync::Arc::new(move |session_id| {
                    let shared = ::std::sync::Arc::clone(&shared);
                    Box::pin(async move {
                        ::ocp_console_usecases::IdentityDirectory::revoke_session(
                            &*shared,
                            &session_id,
                        )
                        .await
                    })
                })
            },
        }
    }};
}

/// Builds the thin console composition without serving it.
pub async fn build_console(config: &ConsoleBinConfig) -> Result<ConsoleServices, AppError> {
    let client = ocp_internal_client::InternalClient::new(
        config.account_url.clone(),
        config.service_token.clone(),
    )
    .map_err(|_| AppError::Config("invalid account service configuration"))?;
    let client = ocp_internal_client::ConsoleClient::new(client);
    let identity = match &config.auth {
        ConsoleAuth::Clerk(clerk_config) => {
            let verifier = ClerkClient::new(copy_clerk_config_pub(clerk_config)?);
            thin_identity!(verifier)
        }
        ConsoleAuth::Dev(dev) => {
            // `docs/specs/console/01-identity.md` dev-mode rule 2: boot
            // announces the mode loudly, exactly like the dev composition.
            tracing::warn!(
                email = dev.email(),
                "DEV AUTH ACTIVE: console skips Clerk verification; every request is the dev member; never use in production"
            );
            thin_identity!(DevAuth::new(copy_dev_config_pub(dev)?))
        }
    };
    let ops = thin_console_ops(client, identity);
    let web_config = copy_web_config_pub(&config.web)?;
    let router = build_console_router(ops, web_config);
    Ok(ConsoleServices {
        router,
        bind: config.web.bind().to_owned(),
    })
}

fn copy_web_config_pub(source: &WebConfig) -> Result<WebConfig, AppError> {
    WebConfig::new(
        source.bind().to_owned(),
        source.public_base_url().to_owned(),
    )
    .map_err(|_| AppError::Config("invalid console configuration"))
    .map(|config| {
        let config = config.with_clerk(source.clerk_frontend_api(), source.sign_in_url());
        if source.dev_auth() {
            config.with_dev_auth()
        } else {
            config
        }
    })
}

fn copy_dev_config_pub(source: &DevAuthConfig) -> Result<DevAuthConfig, AppError> {
    DevAuthConfig::new(
        source.email().to_owned(),
        source.bootstrap_admin_emails().to_vec(),
    )
    .map_err(|_| AppError::Config("invalid dev auth configuration"))
}

fn copy_clerk_config_pub(source: &ClerkConfig) -> Result<ClerkConfig, AppError> {
    ClerkConfig::new(
        source.frontend_api().to_owned(),
        source.backend_api().to_owned(),
        ClerkSecret::new(source.secret().expose().to_owned()),
        source.bootstrap_admin_emails().to_vec(),
    )
    .map_err(|_| AppError::Config("invalid clerk configuration"))
}

/// Runs the console binary until ctrl-c.
pub async fn run_console(config: ConsoleBinConfig) -> Result<(), AppError> {
    let services = build_console(&config).await?;
    drop(config);
    crate::serve::serve_single(services.router(), services.bind().to_owned(), "console").await
}
