//! Adapter selection and feature-service composition.

use std::sync::Arc;

use axum::Router;
use ocp_console_clerk::{ClerkClient, ClerkConfig, ClerkSecret};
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
use crate::shared_storage::SharedStorage;
use crate::shared_upstream::SharedUpstream;
use crate::system::{hex, now_unix_millis, now_unix_seconds, secure_random_bytes};
use crate::{
    AppConfig, AppError, ProductionAdmin, ProductionConsole, ProductionEdge, ProductionForwarder,
    ProductionStorage, ProductionUpstream,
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
    let key_ids = seed_upstream_keys(config, &storage).await?;
    let upstream = build_upstream(config)?;
    let storage_arc = Arc::new(storage.clone());
    let sink = ocp_edge_forward::spawn_usage_sink!(storage_arc);
    let clock: ClockFn = Arc::new(now_unix_millis);
    let ids: IdGenFn = Arc::new(|| format!("ur-{}", hex(&secure_random_bytes())));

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
        Arc::clone(&storage_arc),
        KeyPool::new(key_ids.clone()),
        rewrite,
        clock,
        ids,
        sink,
    );
    let forwarder = Arc::new(forwarder);
    let open = ocp_edge_http::erase_inference!(Arc::clone(&forwarder));

    let inspector = ForwardPoolInspector::new(Arc::clone(&forwarder), key_ids);
    let admin: ProductionAdmin = AdminService::new(
        storage.clone(),
        Box::new(inspector),
        Box::new(secure_random_bytes),
        Box::new(now_unix_seconds),
    );
    let admin = Arc::new(admin);

    let console_web = build_console(config, storage, upstream)?;
    let web = Arc::new(console_web);
    let console_ops = ocp_console_web::erase_console!(web);
    let console_config = copy_web_config(config.console_web())?;
    let console_router = build_console_router(console_ops, console_config);

    let edge_config = copy_edge_config(config.edge_http())?;
    let routes = inference_router(open).merge(admin_router(admin, config.admin_keys()));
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

async fn seed_upstream_keys(
    config: &AppConfig,
    storage: &SharedStorage,
) -> Result<Vec<KeyId>, AppError> {
    let now = now_unix_seconds();
    let mut ids = Vec::with_capacity(config.upstream_keys().len());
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
        ids.push(id);
    }
    Ok(ids)
}

fn build_upstream(config: &AppConfig) -> Result<SharedUpstream, AppError> {
    let client_config = copy_upstream_config(config.upstream())?;
    let client = OpenCodeGoClient::new(client_config)
        .map_err(|_| AppError::Adapter("opencode-go client construction failed"))?;
    Ok(SharedUpstream::new(client))
}

fn build_console(
    config: &AppConfig,
    storage: SharedStorage,
    upstream: SharedUpstream,
) -> Result<ProductionConsole, AppError> {
    let clerk_config = copy_clerk_config(config.clerk())?;
    let clerk = ClerkClient::new(clerk_config);
    let web_config = copy_web_config(config.console_web())?;
    Ok(ConsoleWeb::new(
        storage,
        upstream,
        clerk,
        web_config,
        Box::new(secure_random_bytes),
        Box::new(now_unix_seconds),
    ))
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
    .map(|config| config.with_clerk(source.clerk_frontend_api(), source.sign_in_url()))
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
