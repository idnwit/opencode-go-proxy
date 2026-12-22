//! Adapter selection and feature-service composition for the single-process
//! dev/test path (both roles in one process, in-memory storage).

use std::sync::Arc;

use axum::Router;
use ocp_console_clerk::{ClerkClient, DevAuth};
use ocp_console_web::{ConsoleWeb, console_router as build_console_router};
use ocp_edge_forward::{ClockFn, Forwarder, IdGenFn, ProviderRouter, SharedAliases};
use ocp_edge_http::{HttpConfig, HttpServer, inference_router};
use ocp_kernel_keypool::KeyPool;
use ocp_pipeline_transforms::IngressRewriteConfig;
use ocp_storage_contract::{AliasStore, KeyPoolStore, StoredUpstreamKey};
use ocp_upstream_opencode_go::OpenCodeGoClient;

use crate::config::{
    ConsoleAuth, copy_clerk_config, copy_dev_config, copy_upstream_config, copy_web_config,
};
use crate::pool::ForwardPoolInspector;
use crate::provider_registry::WiredProviderCatalog;
use crate::seeding::seed_boot_keys;
use crate::shared_storage::SharedStorage;
use crate::shared_upstream::{PROVIDER_OPENCODE_GO, SharedUpstream};
use crate::system::{hex, now_unix_millis, now_unix_seconds, secure_random_bytes};
use crate::{
    AppConfig, AppError, ProductionEdge, ProductionForwarder, ProductionStorage, ProductionUpstream,
};

/// Fully wired application services before serving starts.
pub struct AppServices {
    edge: ProductionEdge,
    console_router: Router,
    storage: ProductionStorage,
}

impl AppServices {
    /// Creates wired services from concrete adapters chosen by this composition root.
    pub(crate) fn new(
        edge: ProductionEdge,
        console_router: Router,
        storage: ProductionStorage,
    ) -> Self {
        Self {
            edge,
            console_router,
            storage,
        }
    }

    /// Returns the inference edge server.
    pub fn edge(&self) -> &ProductionEdge {
        &self.edge
    }

    /// Returns a clone of the server-rendered console router.
    pub fn console_router(&self) -> Router {
        self.console_router.clone()
    }

    /// Returns the shared in-memory storage handle for composition tests.
    pub fn storage(&self) -> &ProductionStorage {
        &self.storage
    }
}

/// Builds concrete adapters and feature services without serving them.
///
/// Wiring order matters: storage is seeded with configured upstream-key
/// material first, the forwarder becomes the sole runtime key-pool owner, and
/// the console receives an inspector handle to that same owner rather than a
/// copy. The edge serves inference endpoints only; admin actions live in the
/// console htmx `/admin/*` routes.
pub async fn build(config: &AppConfig) -> Result<AppServices, AppError> {
    assert_storage_ports::<ProductionStorage>();
    assert_upstream_port::<ProductionUpstream>();

    let storage = SharedStorage::new();
    seed_boot_keys(config.upstream_keys(), &storage).await?;
    let upstream = build_upstream(config)?;
    let storage_arc = Arc::new(storage.clone());
    let aliases = SharedAliases::new();
    seed_alias_runtime(&aliases, &storage).await?;

    // Boot reconciliation (`docs/specs/core/02-key-pool.md` key-states rule
    // 2): the in-process runtime pool seeds from every stored upstream key.
    let stored_keys = storage
        .list_upstream_keys()
        .await
        .map_err(|_| AppError::Adapter("upstream key storage unreadable at boot"))?;
    let keypool = boot_pool(&stored_keys);
    let forwarder = Arc::new(wire_forwarder(
        config,
        storage_arc,
        upstream.clone(),
        keypool,
    ));
    // The catalog/meter poll runs as the same bounded background loop as the
    // proxy composition: boot never blocks serving on upstream I/O and the
    // last-known catalog keeps refreshing for console alias editing.
    let (_first_sync_tx, first_sync_rx) = tokio::sync::watch::channel(true);
    crate::meter_poll::spawn_meter_poll_loop(
        Arc::clone(&forwarder),
        crate::meter_poll::DEFAULT_METER_POLL_INTERVAL_SECS,
        first_sync_rx,
    );

    let console_router = build_console(
        config,
        storage.clone(),
        upstream,
        Arc::clone(&forwarder),
        aliases.clone(),
    )?;
    let edge_config = copy_edge_config(config.edge_http())?;
    let router = ProviderRouter::new()
        .with_provider(PROVIDER_OPENCODE_GO, Arc::clone(&forwarder))
        .with_aliases(aliases);
    let edge = HttpServer::new(edge_config, inference_router(Arc::new(router)));
    Ok(AppServices::new(edge, console_router, storage))
}

/// Seeds the in-process alias router from storage; drafts and disabled
/// aliases stay out because they have no servable install
/// (`docs/specs/core/10-model-aliases.md` Catalog).
async fn seed_alias_runtime(
    aliases: &SharedAliases,
    storage: &SharedStorage,
) -> Result<(), AppError> {
    let stored = storage
        .list_aliases()
        .await
        .map_err(|_| AppError::Adapter("alias storage unreadable at boot"))?;
    aliases.replace_definitions(
        stored
            .iter()
            .filter(|alias| alias.enabled())
            .filter_map(|alias| alias.definition().ok())
            .collect(),
    );
    Ok(())
}

fn wire_forwarder(
    config: &AppConfig,
    storage: Arc<SharedStorage>,
    upstream: SharedUpstream,
    keypool: KeyPool,
) -> ProductionForwarder {
    let validator = ocp_edge_forward::ValidateMode::Local(ocp_edge_forward::LocalValidate::new(
        Arc::clone(&storage),
    ));
    let key_material = ocp_edge_forward::MaterialMode::Local(
        ocp_edge_forward::StorageKeyMaterial::new(Arc::clone(&storage)),
    );
    let sink = ocp_edge_forward::spawn_usage_sink(&storage);
    // OpenCodeGoConfig carries the full service base URL, including its path
    // (`/inference/go` in production). The upstream adapter concatenates that
    // base URL with the downstream suffix, so no path prefix is applied here;
    // the rewrite still owns headers and the sanctioned body edit.
    let rewrite = IngressRewriteConfig::new(
        String::new(),
        config.upstream().user_agent().to_owned(),
        config.inject_include_usage(),
    );
    let clock: ClockFn = Arc::new(now_unix_millis);
    let ids: IdGenFn = Arc::new(|| format!("ur-{}", hex(&secure_random_bytes())));
    Forwarder::new(
        upstream,
        validator,
        key_material,
        keypool,
        rewrite,
        Some(std::sync::Arc::new(
            ocp_upstream_opencode_go::OpenCodeGoUsageExtension,
        )),
        clock,
        ids,
        sink,
    )
}

fn assert_storage_ports<T>()
where
    T: ocp_storage_contract::AccountStore
        + ocp_storage_contract::UsageStore
        + ocp_storage_contract::QuotaStore
        + ocp_storage_contract::KeyPoolStore
        + ocp_storage_contract::AliasStore,
{
}

fn assert_upstream_port<T: ocp_upstream_contract::UpstreamClient>() {}

/// Seeds the runtime pool from stored key records: every key enters, and
/// operator-disabled records seed disabled so enablement survives restarts
/// (`docs/specs/core/02-key-pool.md` key-states rule 2).
pub(crate) fn boot_pool(stored: &[StoredUpstreamKey]) -> KeyPool {
    let mut pool = KeyPool::new(stored.iter().map(|key| key.id().clone()).collect());
    // Every id comes from the same list the pool was built with, so the key
    // is always known here; rejections are impossible by construction and
    // logged rather than silently dropped.
    for key in stored.iter().filter(|key| !key.enabled()) {
        if let Err(error) = pool.set_enabled(key.id(), false) {
            tracing::warn!(code = error.code(), "boot pool seeding skipped a key");
        }
    }
    seed_free_models_eligibility(&mut pool, stored);
    pool
}

/// Applies stored free-model eligibility to the boot pool: records with
/// free-models disabled seed disabled so the operator choice survives
/// restarts.
fn seed_free_models_eligibility(pool: &mut KeyPool, stored: &[StoredUpstreamKey]) {
    for key in stored.iter().filter(|key| !key.free_models_enabled()) {
        if let Err(error) = pool.set_free_models_enabled(key.id(), false) {
            tracing::warn!(code = error.code(), "boot pool seeding skipped a key");
        }
    }
}

fn build_upstream(config: &AppConfig) -> Result<SharedUpstream, AppError> {
    let client_config = copy_upstream_config(config.upstream())?;
    let client = OpenCodeGoClient::new(client_config)
        .map_err(|_| AppError::Adapter("opencode-go client construction failed"))?;
    Ok(SharedUpstream::from_opencode_go(client))
}

/// Builds the console router, branching on the identity mode.
///
/// Each branch builds its concrete `ConsoleWeb` with the mode's verifier and
/// hands it to the router; no boxed service closure crosses the mode boundary.
fn build_console(
    config: &AppConfig,
    storage: SharedStorage,
    upstream: SharedUpstream,
    forwarder: Arc<ProductionForwarder>,
    aliases: SharedAliases,
) -> Result<Router, AppError> {
    let web_config = copy_web_config(config.console_web())?;
    match config.auth() {
        ConsoleAuth::Clerk(source) => {
            let clerk = ClerkClient::new(copy_clerk_config(source)?);
            let web = ConsoleWeb::new(
                storage,
                upstream,
                clerk,
                web_config.clone(),
                Box::new(secure_random_bytes),
                Box::new(now_unix_seconds),
                Box::new(ForwardPoolInspector::new(forwarder, aliases)),
            )
            .with_bootstrap_admins(config.auth().bootstrap_admin_emails().to_vec())
            .with_provider_catalog(Arc::new(WiredProviderCatalog::single(PROVIDER_OPENCODE_GO)));
            Ok(build_console_router(web, web_config))
        }
        ConsoleAuth::Dev(dev) => {
            // `docs/specs/console/01-identity.md` dev-mode rule 2: the mode
            // never activates silently — boot announces it loudly.
            tracing::warn!(
                email = dev.email(),
                "DEV AUTH ACTIVE: console skips Clerk verification; every request is the dev member; never use in production"
            );
            let dev_auth = DevAuth::new(copy_dev_config(dev)?);
            let web = ConsoleWeb::new(
                storage,
                upstream,
                dev_auth,
                web_config.clone(),
                Box::new(secure_random_bytes),
                Box::new(now_unix_seconds),
                Box::new(ForwardPoolInspector::new(forwarder, aliases)),
            )
            .with_bootstrap_admins(config.auth().bootstrap_admin_emails().to_vec())
            .with_provider_catalog(Arc::new(WiredProviderCatalog::single(PROVIDER_OPENCODE_GO)));
            Ok(build_console_router(web, web_config))
        }
    }
}

fn copy_edge_config(source: &HttpConfig) -> Result<HttpConfig, AppError> {
    HttpConfig::new(source.bind().to_owned())
        .map_err(|_| AppError::Config("invalid edge bind address"))
}
