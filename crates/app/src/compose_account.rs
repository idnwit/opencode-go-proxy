//! Composition root of the account-service binary.
//!
//! The account service owns the storage port exclusively
//! (`docs/architecture/04-three-service.md` process topology rule 3): every
//! persisted record type lives behind this one process. The binary composes
//! the durable SQLite adapter so accounts, tokens, quotas, teams, usage, and
//! key metadata survive restarts. One listener serves the merged `/internal/`
//! and `/admin/` surfaces, resolving the one-listener-or-two open question of
//! the architecture doc in favor of one: the surfaces already carry their
//! own authentication and splitting listeners buys no isolation on loopback.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use ocp_account::{AccountCore, AccountServiceConfig, ServiceToken, account_router};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_sqlite::SqliteStorage;

use crate::AppError;
use crate::env::{optional, required_list};
use crate::system::{now_unix_seconds, secure_random_bytes};

/// Account-service listener address.
pub const ENV_ACCOUNT_BIND: &str = "OCP_ACCOUNT_BIND";
/// Default account-service listener.
pub const DEFAULT_ACCOUNT_BIND: &str = "127.0.0.1:8082";
/// Account-service SQLite database path.
pub const ENV_ACCOUNT_DB_PATH: &str = "OCP_ACCOUNT_DB_PATH";
/// Default account-service SQLite database path.
pub const DEFAULT_ACCOUNT_DB_PATH: &str = "ocp-account.sqlite";

/// Static configuration of the account-service binary.
pub struct AccountBinConfig {
    bind: String,
    db_path: String,
    proxy_token: ServiceToken,
    console_token: ServiceToken,
    admin_keys: Vec<String>,
    upstream_keys: Vec<String>,
    bootstrap_admin_emails: Vec<String>,
}

impl AccountBinConfig {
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
        Ok(Self {
            bind: parse_bind(&vars)?,
            db_path: parse_db_path(&vars)?,
            proxy_token: parse_service_token(
                &vars,
                crate::config::ENV_SERVICE_TOKEN_PROXY,
                "missing proxy service token",
                "proxy service token too short",
            )?,
            console_token: parse_service_token(
                &vars,
                crate::config::ENV_SERVICE_TOKEN_CONSOLE,
                "missing console service token",
                "console service token too short",
            )?,
            admin_keys: parse_admin_keys(&vars)?,
            upstream_keys: parse_upstream_keys(&vars)?,
            bootstrap_admin_emails: parse_csv(&vars, crate::config::ENV_BOOTSTRAP_ADMIN_EMAILS),
        })
    }

    /// Loads configuration from the process environment.
    pub fn from_env() -> Result<Self, AppError> {
        let pairs = std::env::vars_os()
            .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)));
        Self::from_pairs(pairs)
    }

    /// Returns the listener bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }

    /// Returns the SQLite database path.
    pub fn db_path(&self) -> &str {
        &self.db_path
    }
}

fn parse_bind(vars: &HashMap<String, String>) -> Result<String, AppError> {
    let bind = optional(vars, ENV_ACCOUNT_BIND, DEFAULT_ACCOUNT_BIND);
    if !crate::validate::valid_bind(&bind) {
        return Err(AppError::Config("invalid account bind address"));
    }
    Ok(bind)
}

fn parse_db_path(vars: &HashMap<String, String>) -> Result<String, AppError> {
    let db_path = match vars.get(ENV_ACCOUNT_DB_PATH) {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(AppError::Config("invalid account db path"));
            }
            trimmed.to_owned()
        }
        None => DEFAULT_ACCOUNT_DB_PATH.to_owned(),
    };
    if Path::new(&db_path).is_dir() {
        return Err(AppError::Config("invalid account db path"));
    }
    Ok(db_path)
}

fn parse_service_token(
    vars: &HashMap<String, String>,
    env: &str,
    missing: &'static str,
    too_short: &'static str,
) -> Result<ServiceToken, AppError> {
    let raw = crate::config::service_token_input(vars, env).ok_or(AppError::Config(missing))?;
    ServiceToken::new(raw).map_err(|_| AppError::Config(too_short))
}

fn parse_csv(vars: &HashMap<String, String>, env: &str) -> Vec<String> {
    vars.get(env)
        .map(|raw| {
            raw.split(',')
                .map(|part| part.trim().to_owned())
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

fn parse_admin_keys(vars: &HashMap<String, String>) -> Result<Vec<String>, AppError> {
    let admin_keys = required_list(vars, crate::config::ENV_ADMIN_KEYS, "missing admin keys")?;
    if admin_keys
        .iter()
        .any(|key| key.len() < crate::config::MIN_ADMIN_KEY_LEN)
    {
        return Err(AppError::Config("admin key too short"));
    }
    Ok(admin_keys)
}

fn parse_upstream_keys(vars: &HashMap<String, String>) -> Result<Vec<String>, AppError> {
    // Optional boot-time upstream key seeding: runtime key management is
    // the machine admin API; seeding exists so a fresh deployment routes
    // before the first admin operation.
    let upstream_keys = parse_csv(vars, crate::config::ENV_UPSTREAM_KEYS);
    if upstream_keys
        .iter()
        .any(|key| !crate::validate::valid_upstream_key(key))
    {
        return Err(AppError::Config("malformed upstream key"));
    }
    Ok(upstream_keys)
}

/// Wired account-service pieces before serving.
pub struct AccountServices {
    router: Router,
    storage: SqliteStorage,
    bind: String,
}

impl AccountServices {
    /// Returns the service router covering `/internal/` and `/admin/`.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Returns the storage handle.
    ///
    /// Exposed for composition tests that seed members, tokens, and upstream
    /// keys before boot; the binary itself never touches it past seeding.
    pub fn storage(&self) -> &SqliteStorage {
        &self.storage
    }

    /// Returns the configured bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }
}

/// Builds the account-service composition without serving it.
pub async fn build_account(config: &AccountBinConfig) -> Result<AccountServices, AppError> {
    let storage = SqliteStorage::open(&config.db_path)
        .await
        .map_err(|_| AppError::Adapter("account storage initialization failed"))?;
    seed_boot_keys(config, &storage).await?;
    let randomness: ocp_account::SharedRandomness = Arc::new(secure_random_bytes);
    let clock: ocp_account::ClockSource = Arc::new(now_unix_seconds);
    let core = AccountCore::new(storage.clone(), randomness, clock)
        .with_bootstrap_admins(config.bootstrap_admin_emails.clone());
    let service_config = AccountServiceConfig::new_pair(
        config.proxy_token.clone(),
        config.console_token.clone(),
        config.admin_keys.clone(),
    );
    let router = account_router(&service_config, Arc::new(core));
    Ok(AccountServices {
        router,
        storage,
        bind: config.bind.clone(),
    })
}

/// Seeds configured upstream keys under positional reserved ids
/// `boot-key-1..N`.
///
/// The whole plan validates before any write: duplicate configured secrets
/// and secrets already stored under a different id fail closed with no
/// mutation. Valid writes apply as one atomic batch. Re-seeding an existing
/// reserved id refreshes key material while preserving stored enablement,
/// last-enablement instant, and disable cause. Removing an entry leaves its
/// stored key untouched; operators disable keys through the admin or console
/// API.
async fn seed_boot_keys(
    config: &AccountBinConfig,
    storage: &SqliteStorage,
) -> Result<(), AppError> {
    let now = now_unix_seconds();
    let existing = storage
        .list_upstream_keys()
        .await
        .map_err(|_| seeding_failed())?;
    let desired = build_boot_plan(&existing, &config.upstream_keys, now)?;
    storage
        .upsert_upstream_keys(&desired)
        .await
        .map_err(|_| seeding_failed())?;
    Ok(())
}

/// Validates the full boot seeding plan against stored records.
fn build_boot_plan(
    existing: &[StoredUpstreamKey],
    secrets: &[String],
    now: u64,
) -> Result<Vec<StoredUpstreamKey>, AppError> {
    let mut seen = HashSet::new();
    let mut plan = Vec::with_capacity(secrets.len());
    for (index, secret) in secrets.iter().enumerate() {
        let id = KeyId::new(format!("boot-key-{}", index + 1));
        if !seen.insert(secret.as_str()) {
            return Err(seeding_failed());
        }
        let collision = existing
            .iter()
            .any(|key| key.id() != &id && key.secret().expose() == secret);
        if collision {
            return Err(seeding_failed());
        }
        let record = match existing.iter().find(|key| key.id() == &id) {
            Some(current) => StoredUpstreamKey::new(
                id,
                UpstreamKeySecret::new(secret.clone()),
                current.enabled(),
                current.created_at_unix(),
            )
            .with_last_enabled_at_unix(current.last_enabled_at_unix())
            .with_disable_cause(current.disable_cause()),
            None => StoredUpstreamKey::new(id, UpstreamKeySecret::new(secret.clone()), true, now),
        };
        plan.push(record);
    }
    Ok(plan)
}

fn seeding_failed() -> AppError {
    AppError::Adapter("upstream key seeding failed")
}

/// Runs the account-service binary until ctrl-c.
pub async fn run_account(config: AccountBinConfig) -> Result<(), AppError> {
    let services = build_account(&config).await?;
    drop(config);
    crate::serve::serve_single(services.router(), services.bind().to_owned(), "account").await
}
