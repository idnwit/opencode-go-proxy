//! Console identity configuration parsing.

use std::collections::HashMap;

use ocp_console_clerk::{
    ClerkConfig, ClerkSecret, DevAuthConfig, PublishableKey, derive_sign_in_url,
    parse_secret_key_env,
};
use ocp_console_web::WebConfig;

use super::env_vars::{
    DEFAULT_CLERK_BACKEND_API, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API,
    ENV_CLERK_FRONTEND_API, ENV_CLERK_PUBLISHABLE_KEY, ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL,
    ENV_DEV_AUTH_EMAIL,
};
use super::parse::optional_list;
use crate::AppError;
use crate::env::{optional, required, required_list};
use crate::validate::{valid_service_url, valid_sign_in_url};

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

pub(super) fn trimmed_optional(vars: &HashMap<String, String>, key: &str) -> Option<String> {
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
