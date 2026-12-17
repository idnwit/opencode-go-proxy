//! Adapter selection and feature-service composition.

use std::sync::Arc;

use axum::Router;
use ocp_console_clerk::{ClerkClient, ClerkConfig, ClerkSecret, DevAuth, DevAuthConfig};
use ocp_console_web::{ConsoleWeb, WebConfig, console_router as build_console_router};
use ocp_edge_admin::AdminService;
use ocp_edge_forward::{ClockFn, Forwarder, IdGenFn};
use ocp_edge_http::{HttpConfig, HttpServer, inference_router};
use ocp_kernel_keypool::{KeyId, KeyPool};
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_contract::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
use ocp_upstream_opencode_go::{OpenCodeGoClient, OpenCodeGoConfig};

use crate::admin_edge::admin_router;
use crate::pool::ForwardPoolInspector;
use crate::pool_sync::spawn_pool_sync_loop;
use crate::shared_storage::SharedStorage;
use crate::shared_upstream::SharedUpstream;
use crate::system::{hex, now_unix_millis, now_unix_seconds, secure_random_bytes};
use crate::{
    AppConfig, AppError, ProductionAdmin, ProductionEdge, ProductionForwarder, ProductionStorage,
    ProductionUpstream,
};

/// Fully wired application services before serving starts.
pub struct AppServices {
    edge: ProductionEdge,
    console_router: Router,
    console_bind: String,
}

impl AppServices {
    /// Creates wired services from concrete adapters chosen by this composition root.
    pub fn new(edge: ProductionEdge, console_router: Router, console_bind: String) -> Self {
        Self {
            edge,
            console_router,
            console_bind,
        }
    }

    /// Returns the inference and admin edge server.
    pub fn edge(&self) -> &ProductionEdge {
        &self.edge
    }

    /// Returns a clone of the server-rendered console router.
    pub fn console_router(&self) -> Router {
        self.console_router.clone()
    }

    /// Returns the console bind address.
    pub fn console_bind(&self) -> &str {
        &self.console_bind
    }

    pub(crate) fn into_parts(self) -> (ProductionEdge, Router, String) {
        (self.edge, self.console_router, self.console_bind)
    }
}

/// Builds concrete adapters and feature services without serving them.
///
/// Wiring order matters: storage is seeded with configured upstream-key
/// material first, the forwarder becomes the sole runtime key-pool owner, and
/// admin receives an inspector handle to that same owner rather than a copy.
pub async fn build(config: &AppConfig) -> Result<AppServices, AppError> {
    assert_storage_ports::<ProductionStorage>();
    assert_upstream_port::<ProductionUpstream>();

    let storage = SharedStorage::new();
    let remote = config.account_service();
    // Remote mode receives all key material through pool sync; configured
    // upstream keys are an in-process-only input and never seeded there.
    if remote.is_none() {
        seed_upstream_keys(config, &storage).await?;
    }
    let upstream = build_upstream(config)?;
    let storage_arc = Arc::new(storage.clone());
    let clock: ClockFn = Arc::new(now_unix_millis);
    let ids: IdGenFn = Arc::new(|| format!("ur-{}", hex(&secure_random_bytes())));

    // Boot reconciliation (`docs/specs/core/02-key-pool.md` key-states rule
    // 2): the in-process runtime pool seeds from every stored upstream key.
    // Remote mode starts empty per `06-account-service.md` pool-sync rule 0:
    // before the first successful sync the runtime pool is empty and
    // validation fails closed.
    let keypool = if remote.is_some() {
        KeyPool::new(vec![])
    } else {
        let stored_keys = storage
            .list_upstream_keys()
            .await
            .map_err(|_| AppError::Adapter("upstream key storage unreadable at boot"))?;
        boot_pool(&stored_keys)
    };

    // Mode selection: in-process adapters over storage, or remote adapters
    // over the account service internal API. Both branches produce the same
    // concrete forwarder type through the mode enums.
    let (validator, key_material, sink, sync_driver) = match remote {
        None => (
            ocp_edge_forward::ValidateMode::Local(ocp_edge_forward::LocalValidate::new(
                Arc::clone(&storage_arc),
            )),
            ocp_edge_forward::MaterialMode::Local(ocp_edge_forward::StorageKeyMaterial::new(
                Arc::clone(&storage_arc),
            )),
            ocp_edge_forward::spawn_usage_sink(&storage_arc),
            None,
        ),
        Some(account) => {
            let client = ocp_internal_client::InternalClient::new(
                account.url().to_owned(),
                account.token().clone(),
            )
            .map_err(|_| AppError::Config("invalid account service configuration"))?;
            let material = ocp_edge_forward::SharedKeyMaterial::new();
            (
                ocp_edge_forward::ValidateMode::Remote(ocp_internal_client::RemoteValidate::new(
                    client.clone(),
                )),
                ocp_edge_forward::MaterialMode::Remote(material.clone()),
                ocp_internal_client::remote_usage_sink(client.clone()),
                Some((client, material, account.sync_interval_secs())),
            )
        }
    };

    // OpenCodeGoConfig carries the full service base URL, including its path
    // (`/inference/go` in production). The upstream adapter concatenates that
    // base URL with the downstream suffix, so no additional path prefix is
    // applied here; the rewrite still owns headers and the sanctioned body edit.
    let rewrite = IngressRewriteConfig::new(
        String::new(),
        config.upstream().user_agent().to_owned(),
        config.inject_include_usage(),
    );
    let forwarder: ProductionForwarder = Forwarder::new(
        upstream.clone(),
        validator,
        key_material,
        keypool,
        rewrite,
        clock,
        ids,
        sink,
    );
    let forwarder = Arc::new(forwarder);
    if let Some((client, material, interval)) = sync_driver {
        let (first_sync, _) = tokio::sync::watch::channel(false);
        spawn_pool_sync_loop(
            Arc::clone(&forwarder),
            client,
            material,
            interval,
            Arc::new(now_unix_millis),
            first_sync,
        );
    }

    let inspector = ForwardPoolInspector::new(Arc::clone(&forwarder));
    let admin: ProductionAdmin = AdminService::new(
        storage.clone(),
        Box::new(inspector),
        Box::new(secure_random_bytes),
        Box::new(now_unix_seconds),
    );
    let admin = Arc::new(admin);

    let console_router = build_console(config, storage, upstream, Arc::clone(&forwarder))?;

    let edge_config = copy_edge_config(config.edge_http())?;
    let routes =
        inference_router(Arc::clone(&forwarder)).merge(admin_router(admin, config.admin_keys()));
    let edge = HttpServer::new(edge_config, routes);
    Ok(AppServices::new(
        edge,
        console_router,
        config.console_web().bind().to_owned(),
    ))
}

fn assert_storage_ports<T>()
where
    T: ocp_storage_contract::AccountStore
        + ocp_storage_contract::UsageStore
        + ocp_storage_contract::QuotaStore
        + ocp_storage_contract::KeyPoolStore,
{
}

fn assert_upstream_port<T: ocp_upstream_contract::UpstreamClient>() {}

/// Seeds configured keys under positional reserved ids `boot-key-1..N`.
///
/// The in-process adapter is fresh per boot, so seeding never reconciles
/// old entries; the durable account service documents the same positional
/// reserved-id semantics for re-seeding and key removal.
async fn seed_upstream_keys(config: &AppConfig, storage: &SharedStorage) -> Result<(), AppError> {
    let now = now_unix_seconds();
    for (index, secret) in config.upstream_keys().iter().enumerate() {
        let id = KeyId::new(format!("boot-key-{}", index + 1));
        let record = StoredUpstreamKey::new(
            id.clone(),
            UpstreamKeySecret::new(secret.clone()),
            true,
            now,
        );
        storage
            .upsert_upstream_key(&record)
            .await
            .map_err(|_| AppError::Adapter("upstream key storage seeding failed"))?;
    }
    Ok(())
}

/// Seeds the runtime pool from stored key records: every key enters, and
/// operator-disabled records seed disabled so enablement survives restarts
/// (`docs/specs/core/02-key-pool.md` key-states rule 2).
pub(crate) fn boot_pool(stored: &[StoredUpstreamKey]) -> KeyPool {
    let mut pool = KeyPool::new(stored.iter().map(|key| key.id().clone()).collect());
    for key in stored.iter().filter(|key| !key.enabled()) {
        // Every id comes from the same list the pool was built with, so the
        // key is always known here.
        if let Err(error) = pool.set_enabled(key.id(), false) {
            tracing::warn!(code = error.code(), "boot pool seeding skipped a key");
        }
    }
    pool
}

fn build_upstream(config: &AppConfig) -> Result<SharedUpstream, AppError> {
    let client_config = copy_upstream_config(config.upstream())?;
    let client = OpenCodeGoClient::new(client_config)
        .map_err(|_| AppError::Adapter("opencode-go client construction failed"))?;
    Ok(SharedUpstream::new(client))
}

/// Builds the console router, branching on the identity mode.
///
/// Each branch builds its concrete `ConsoleWeb` with the mode's verifier and
/// hands it to the router, which returns one axum `Router`; no boxed service
/// closure crosses the mode boundary.
fn build_console(
    config: &AppConfig,
    storage: SharedStorage,
    upstream: SharedUpstream,
    forwarder: Arc<ProductionForwarder>,
) -> Result<Router, AppError> {
    let web_config = copy_web_config(config.console_web())?;
    match config.auth() {
        crate::config::ConsoleAuth::Clerk(source) => {
            let clerk_config = copy_clerk_config(source)?;
            let clerk = ClerkClient::new(clerk_config);
            let web = ConsoleWeb::new(
                storage,
                upstream,
                clerk,
                web_config.clone(),
                Box::new(secure_random_bytes),
                Box::new(now_unix_seconds),
                Box::new(ForwardPoolInspector::new(forwarder)),
            );
            Ok(build_console_router(web, web_config))
        }
        crate::config::ConsoleAuth::Dev(dev) => {
            // `docs/specs/console/01-identity.md` dev-mode rule 2: the mode
            // never activates silently — boot announces it loudly.
            tracing::warn!(
                email = dev.email(),
                "DEV AUTH ACTIVE: console skips Clerk verification; every request is the dev member; never use in production"
            );
            let dev_config = copy_dev_config(dev)?;
            let dev_auth = DevAuth::new(dev_config);
            let web = ConsoleWeb::new(
                storage,
                upstream,
                dev_auth,
                web_config.clone(),
                Box::new(secure_random_bytes),
                Box::new(now_unix_seconds),
                Box::new(ForwardPoolInspector::new(forwarder)),
            );
            Ok(build_console_router(web, web_config))
        }
    }
}

fn copy_edge_config(source: &HttpConfig) -> Result<HttpConfig, AppError> {
    HttpConfig::new(source.bind().to_owned())
        .map_err(|_| AppError::Config("invalid edge bind address"))
}

fn copy_web_config(source: &WebConfig) -> Result<WebConfig, AppError> {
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

fn copy_dev_config(source: &DevAuthConfig) -> Result<DevAuthConfig, AppError> {
    DevAuthConfig::new(
        source.email().to_owned(),
        source.bootstrap_admin_emails().to_vec(),
    )
    .map_err(|_| AppError::Config("invalid dev auth configuration"))
}

fn copy_upstream_config(source: &OpenCodeGoConfig) -> Result<OpenCodeGoConfig, AppError> {
    OpenCodeGoConfig::new(source.base_url().to_owned(), source.user_agent().to_owned())
        .map_err(|_| AppError::Config("invalid upstream configuration"))
}

fn copy_clerk_config(source: &ClerkConfig) -> Result<ClerkConfig, AppError> {
    ClerkConfig::new(
        source.frontend_api().to_owned(),
        source.backend_api().to_owned(),
        ClerkSecret::new(source.secret().expose().to_owned()),
        source.bootstrap_admin_emails().to_vec(),
    )
    .map_err(|_| AppError::Config("invalid clerk configuration"))
}

#[cfg(test)]
mod tests {
    use ocp_kernel_keypool::{KeyId, KeyLifecycle, SessionId};

    use super::*;

    fn stored(id: &str, enabled: bool) -> StoredUpstreamKey {
        StoredUpstreamKey::new(
            KeyId::new(id),
            UpstreamKeySecret::new(format!("oc_sk_test_{id}")),
            enabled,
            1_000,
        )
    }

    /// Boot reconciliation: every stored key seeds the runtime pool, not only
    /// config-seeded ones, so console-added keys survive a restart whenever
    /// the storage backend does.
    #[test]
    fn boot_pool_seeds_every_stored_key() {
        let pool = boot_pool(&[stored("boot-key-1", true), stored("ocuk_console", true)]);
        assert_eq!(pool.len(), 2, "case=both keys seed");
        let mut pool = pool;
        let picked: Vec<String> = (0..4)
            .map(|i| {
                pool.select(&SessionId::new(format!("s{i}")), 1_000)
                    .expect("selection")
                    .key_id()
                    .as_str()
                    .to_owned()
            })
            .collect();
        assert!(
            picked.iter().any(|id| id == "ocuk_console"),
            "case=console-added key eligible: {picked:?}"
        );
    }

    /// Disabled-stored keys seed disabled: operator enablement persists
    /// across restarts instead of resetting every key to active.
    #[test]
    fn boot_pool_seeds_disabled_stored_keys_disabled() {
        let mut pool = boot_pool(&[stored("boot-key-1", false)]);
        let statuses = pool.statuses(1_000);
        assert_eq!(
            statuses[0].lifecycle(),
            KeyLifecycle::Disabled,
            "case=disabled seed"
        );
        assert_eq!(
            statuses[0].disabled_reason(),
            Some(ocp_kernel_keypool::DisableReason::Manual),
            "case=manual reason"
        );
        let result = pool.select(&SessionId::new("s"), 1_000);
        assert!(result.is_err(), "case=disabled key never selected");
    }

    /// Enabled keys seed active even when others are disabled.
    #[test]
    fn boot_pool_enabled_keys_stay_active() {
        let pool = boot_pool(&[stored("a", true), stored("b", false)]);
        let statuses = pool.statuses(1_000);
        let active = statuses
            .iter()
            .filter(|s| s.lifecycle() == KeyLifecycle::Active)
            .count();
        assert_eq!(active, 1, "case=one active one disabled");
    }
}
