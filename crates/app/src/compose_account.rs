//! Composition root of the account-service binary.
//!
//! The account service owns the storage port exclusively
//! (`docs/architecture/04-three-service.md` process topology rule 3): every
//! persisted record type lives behind this one process. v1 composes the
//! in-memory adapter — restart-lossy, so this binary is a deployment-shape
//! proof rather than a production persistence story; the durable adapter is
//! final-wave scope. One listener serves the merged `/internal/` and
//! `/admin/` surfaces, resolving the one-listener-or-two open question of
//! the architecture doc in favor of one: the surfaces already carry their
//! own authentication and splitting listeners buys no isolation on loopback.

use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use ocp_account::{AccountCore, AccountServiceConfig, ServiceToken, account_router};
use ocp_kernel_keypool::KeyId;
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_storage_inmem::InMemoryStorage;

use crate::AppError;
use crate::env::{optional, required_list};
use crate::system::{now_unix_seconds, secure_random_bytes};

/// Account-service listener address.
pub const ENV_ACCOUNT_BIND: &str = "OCP_ACCOUNT_BIND";
/// Default account-service listener.
pub const DEFAULT_ACCOUNT_BIND: &str = "127.0.0.1:8082";

/// Static configuration of the account-service binary.
pub struct AccountBinConfig {
    bind: String,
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
        let bind = optional(&vars, ENV_ACCOUNT_BIND, DEFAULT_ACCOUNT_BIND);
        if !crate::validate::valid_bind(&bind) {
            return Err(AppError::Config("invalid account bind address"));
        }
        let proxy_raw =
            crate::config::service_token_input(&vars, crate::config::ENV_SERVICE_TOKEN_PROXY)
                .ok_or(AppError::Config("missing proxy service token"))?;
        let console_raw =
            crate::config::service_token_input(&vars, crate::config::ENV_SERVICE_TOKEN_CONSOLE)
                .ok_or(AppError::Config("missing console service token"))?;
        let proxy_token = ServiceToken::new(proxy_raw)
            .map_err(|_| AppError::Config("proxy service token too short"))?;
        let console_token = ServiceToken::new(console_raw)
            .map_err(|_| AppError::Config("console service token too short"))?;
        let admin_keys = required_list(&vars, crate::config::ENV_ADMIN_KEYS, "missing admin keys")?;
        if admin_keys
            .iter()
            .any(|key| key.len() < crate::config::MIN_ADMIN_KEY_LEN)
        {
            return Err(AppError::Config("admin key too short"));
        }
        // Optional boot-time upstream key seeding: runtime key management is
        // the machine admin API; seeding exists so a fresh deployment routes
        // before the first admin operation. In-memory storage makes seeding
        // mandatory on every boot for now — nothing persists across restarts.
        let upstream_keys = vars
            .get(crate::config::ENV_UPSTREAM_KEYS)
            .map(|raw: &String| {
                raw.split(',')
                    .map(|part| part.trim().to_owned())
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        if upstream_keys
            .iter()
            .any(|key| !crate::validate::valid_upstream_key(key))
        {
            return Err(AppError::Config("malformed upstream key"));
        }
        // Optional; absence fails closed — no provisioned member ever
        // receives the admin role.
        let bootstrap_admin_emails = vars
            .get(crate::config::ENV_BOOTSTRAP_ADMIN_EMAILS)
            .map(|raw: &String| {
                raw.split(',')
                    .map(|part| part.trim().to_owned())
                    .filter(|part| !part.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Ok(Self {
            bind,
            proxy_token,
            console_token,
            admin_keys,
            upstream_keys,
            bootstrap_admin_emails,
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
}

/// Wired account-service pieces before serving.
pub struct AccountServices {
    router: Router,
    storage: InMemoryStorage,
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
    pub fn storage(&self) -> &InMemoryStorage {
        &self.storage
    }

    /// Returns the configured bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }
}

/// Builds the account-service composition without serving it.
pub async fn build_account(config: &AccountBinConfig) -> Result<AccountServices, AppError> {
    let storage = InMemoryStorage::new();
    let now = now_unix_seconds();
    for (index, secret) in config.upstream_keys.iter().enumerate() {
        let record = StoredUpstreamKey::new(
            KeyId::new(format!("boot-key-{}", index + 1)),
            UpstreamKeySecret::new(secret.clone()),
            true,
            now,
        );
        storage
            .upsert_upstream_key(&record)
            .await
            .map_err(|_| AppError::Adapter("upstream key seeding failed"))?;
    }
    let randomness: ocp_account::SharedRandomness = Arc::new(secure_random_bytes);
    let clock: ocp_account::ClockSource = Arc::new(now_unix_seconds);
    let core = AccountCore::new(storage.clone(), randomness, clock)
        .with_bootstrap_admins(config.bootstrap_admin_emails.clone());
    let ops = ocp_account::erase_account!(Arc::new(core));
    let service_config = AccountServiceConfig::new_pair(
        config.proxy_token.clone(),
        config.console_token.clone(),
        config.admin_keys.clone(),
    );
    let router = account_router(&service_config, ops);
    Ok(AccountServices {
        router,
        storage,
        bind: config.bind.clone(),
    })
}

/// Runs the account-service binary until ctrl-c.
pub async fn run_account(config: AccountBinConfig) -> Result<(), AppError> {
    let services = build_account(&config).await?;
    drop(config);
    crate::serve::serve_single(services.router(), services.bind().to_owned(), "account").await
}
