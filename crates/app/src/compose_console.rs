//! Composition root of the combined console-service binary.
//!
//! The console service owns the htmx UI, the account core, durable SQL
//! storage, and the proxy-facing `/proxy/*` API on one listener
//! (`docs/architecture/03-two-binary.md`). UI handlers call console use cases in
//! process through [`ConsoleWeb`], over the account core's storage, live
//! requests, and last-known pool state; no internal console HTTP API or
//! trusted member header exists. Identity verification stays local because
//! Clerk JWTs and dev-mode are provider adapter concerns.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use ocp_account::{AccountCore, ClockSource, LiveRequestEntry, RequestRingBuffer, proxy_router};
use ocp_console_clerk::{ClerkClient, DevAuth};
use ocp_console_usecases::{IdentityDirectory, LiveRequest, LiveRequestLog, SessionVerifier};
use ocp_console_web::{ConsoleWeb, WebConfig, console_router as build_console_router};
use ocp_internal_api::ServiceToken;
use ocp_kernel_accounts::UserId;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use ocp_storage_sql::SqlStorage;

use crate::AppError;
use crate::config::{
    ConsoleAuth, collect, copy_clerk_config, copy_dev_config, copy_web_config, parse_console_auth,
    parse_database_url, parse_optional_upstream_keys, parse_service_token,
};
use crate::env::optional;
use crate::null_upstream::NullUpstream;
use crate::registry_pool::RegistryPoolInspector;
use crate::seeding::seed_boot_keys;
use crate::system::{now_unix_seconds, secure_random_bytes};

/// Wired console-service pieces before serving.
pub struct ConsoleServices {
    router: Router,
    storage: SqlStorage,
    bind: String,
}

impl ConsoleServices {
    /// Returns the combined router serving htmx UI routes and `/proxy/*`.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Returns the storage handle.
    ///
    /// Exposed for composition tests that seed members and inspect persisted
    /// state; the binary itself never touches it past boot seeding.
    pub fn storage(&self) -> &SqlStorage {
        &self.storage
    }

    /// Returns the configured bind address.
    pub(crate) fn bind(&self) -> &str {
        &self.bind
    }
}

/// Static configuration of the console-service binary.
pub struct ConsoleBinConfig {
    web: WebConfig,
    auth: ConsoleAuth,
    database_url: String,
    proxy_token: ServiceToken,
    upstream_keys: Vec<String>,
}

impl fmt::Debug for ConsoleBinConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redacted = ocp_storage_sql::redact_database_url(&self.database_url);
        f.debug_struct("ConsoleBinConfig")
            .field("bind", &self.web.bind())
            .field("database_url", &redacted)
            .finish_non_exhaustive()
    }
}

impl ConsoleBinConfig {
    /// Loads and validates configuration from caller-supplied pairs.
    pub fn from_pairs<I, K, V>(pairs: I) -> Result<Self, AppError>
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let vars = collect(pairs);
        let bind = optional(
            &vars,
            crate::config::ENV_CONSOLE_BIND,
            crate::config::DEFAULT_CONSOLE_BIND,
        );
        let public_base = optional(
            &vars,
            crate::config::ENV_PUBLIC_BASE_URL,
            crate::config::DEFAULT_PUBLIC_BASE_URL,
        );
        if !crate::validate::valid_bind(&bind) {
            return Err(AppError::Config("invalid console bind address"));
        }
        if !crate::validate::valid_public_url(&public_base) {
            return Err(AppError::Config("invalid public base url"));
        }
        let base_web = WebConfig::new(bind, public_base)
            .map_err(|_| AppError::Config("invalid console configuration"))?;
        let proxy_token = parse_service_token(&vars)?;
        let database_url = parse_database_url(&vars)?;
        let upstream_keys = parse_optional_upstream_keys(&vars)?;
        let (web, auth) = parse_console_auth(&vars, base_web)?;
        let web = crate::config::apply_edge_public_url(&vars, web)?;
        Ok(Self {
            web,
            auth,
            database_url,
            proxy_token,
            upstream_keys,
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

    /// Returns the selected database URI.
    pub fn database_url(&self) -> &str {
        &self.database_url
    }
}

/// Builds the combined console-service composition without serving it.
pub async fn build_console(config: &ConsoleBinConfig) -> Result<ConsoleServices, AppError> {
    let storage = SqlStorage::open(&config.database_url)
        .await
        .map_err(|_| AppError::Adapter("account storage initialization failed"))?;
    seed_boot_keys(&config.upstream_keys, &storage).await?;
    let clock: ClockSource = Arc::new(now_unix_seconds);
    let core = Arc::new(AccountCore::new(storage.clone(), clock));
    let bootstrap = config.auth.bootstrap_admin_emails();
    let web_config = copy_web_config(&config.web)?;
    let console = match &config.auth {
        ConsoleAuth::Clerk(clerk_config) => {
            let verifier = ClerkClient::new(copy_clerk_config(clerk_config)?);
            let web = console_web(&core, verifier, bootstrap, copy_web_config(&config.web)?);
            build_console_router(web, web_config)
        }
        ConsoleAuth::Dev(dev) => {
            // `docs/specs/console/01-identity.md` dev-mode rule 2: boot
            // announces the mode loudly, exactly like the dev composition.
            tracing::warn!(
                email = dev.email(),
                "DEV AUTH ACTIVE: console skips Clerk verification; every request is the dev member; never use in production"
            );
            let verifier = DevAuth::new(copy_dev_config(dev)?);
            let web = console_web(&core, verifier, bootstrap, copy_web_config(&config.web)?);
            build_console_router(web, web_config)
        }
    };
    let proxy = proxy_router(config.proxy_token.clone(), Arc::clone(&core));
    Ok(ConsoleServices {
        router: console.merge(proxy),
        storage,
        bind: config.web.bind().to_owned(),
    })
}

/// Builds the console transport over the account core: the pool page renders
/// last-known sync state and never reaches an upstream.
pub(crate) fn console_web<S, V>(
    core: &AccountCore<S>,
    identity: V,
    bootstrap_admins: &[String],
    web_config: WebConfig,
) -> ConsoleWeb<S, NullUpstream, V>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Clone + Send + Sync + 'static,
    V: SessionVerifier + IdentityDirectory,
{
    let clock = Arc::clone(&core.clock);
    ConsoleWeb::new(
        core.storage.clone(),
        NullUpstream,
        identity,
        web_config,
        Box::new(secure_random_bytes),
        Box::new(move || clock()),
        Box::new(RegistryPoolInspector::new(core.registry.clone())),
    )
    .with_bootstrap_admins(bootstrap_admins.to_vec())
    .with_provider_catalog(Arc::new(crate::provider_registry::StaticProviderCatalog))
    .with_live_requests(Arc::new(AccountRingBufferAdapter(Arc::clone(
        core.ring_buffer(),
    ))))
}

/// Runs the console binary until ctrl-c or SIGTERM.
pub async fn run_console(config: ConsoleBinConfig) -> Result<(), AppError> {
    let services = build_console(&config).await?;
    drop(config);
    let compaction = crate::ts_compact::spawn_ts_compaction(
        services.storage().clone(),
        Duration::from_secs(300),
        7 * 86_400,
    );
    let result =
        crate::serve::serve_single(services.router(), services.bind().to_owned(), "console").await;
    compaction.abort();
    result
}

/// Adapts [`RequestRingBuffer`] to [`LiveRequestLog`] for console use cases.
struct AccountRingBufferAdapter(Arc<RequestRingBuffer>);

impl AccountRingBufferAdapter {
    fn map_entry(entry: LiveRequestEntry) -> LiveRequest {
        LiveRequest {
            id: entry.id,
            timestamp_unix_ms: entry.timestamp_unix_ms,
            user_id: entry.user_id,
            downstream_key_id: entry.downstream_key_id,
            upstream_key_id: entry.upstream_key_id,
            session_id: entry.session_id,
            provider: entry.provider,
            protocol: entry.protocol,
            model: entry.model,
            input_tokens: entry.input_tokens,
            output_tokens: entry.output_tokens,
            reasoning_tokens: entry.reasoning_tokens,
            cache_read_tokens: entry.cache_read_tokens,
            cache_write_tokens: entry.cache_write_tokens,
            cost_micro_usd: entry.cost_micro_usd,
            billing_source: entry.billing_source,
            allowance: entry.allowance,
            status: entry.status,
            first_byte_ms: entry.first_byte_ms,
            total_ms: entry.total_ms,
            request_body: entry.request_body,
            response_body: entry.response_body,
        }
    }
}

impl LiveRequestLog for AccountRingBufferAdapter {
    fn recent_all(&self) -> Vec<LiveRequest> {
        self.0
            .recent_all()
            .into_iter()
            .map(Self::map_entry)
            .collect()
    }

    fn recent_for_user(&self, user: &UserId, limit: usize) -> Vec<LiveRequest> {
        self.0
            .recent_for_user(user, limit)
            .into_iter()
            .map(Self::map_entry)
            .collect()
    }
}
