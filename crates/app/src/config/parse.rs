//! Shared environment parsing and typed config copies.

use std::collections::HashMap;
use std::path::Path;

use ocp_console_web::WebConfig;
use ocp_internal_api::ServiceToken;
use ocp_upstream_opencode_go::OpenCodeGoConfig;

use super::auth::trimmed_optional;
use super::env_vars::{
    DEFAULT_DATABASE_URL, ENV_ACCOUNT_DB_PATH, ENV_DATABASE_URL, ENV_EDGE_PUBLIC_URL,
    ENV_SERVICE_TOKEN_PROXY, ENV_UPSTREAM_KEYS,
};
use crate::AppError;
use crate::env::required;
use crate::validate::valid_upstream_key;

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
