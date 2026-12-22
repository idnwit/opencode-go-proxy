#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod assembly_cache;
mod compose;
mod compose_console;
mod compose_proxy;
mod config;
#[cfg(test)]
mod console_tests;
mod env;
mod error;
mod meter_poll;
mod meter_refresh;
mod null_upstream;
mod pool;
mod pool_sync;
mod provider_registry;
mod registry_pool;
mod seeding;
mod serve;
mod shared_storage;
mod shared_upstream;
mod system;
mod ts_compact;
mod usage_rollup;
mod validate;

pub use compose::{AppServices, build};
pub use compose_console::{ConsoleBinConfig, ConsoleServices, build_console, run_console};
pub use compose_proxy::{ProxyBinConfig, ProxyServices, build_proxy, run_proxy};
pub use config::{
    AppConfig, ConsoleAuth, DEFAULT_CLERK_BACKEND_API, DEFAULT_CONSOLE_BIND,
    DEFAULT_CONSOLE_SERVICE_URL, DEFAULT_DATABASE_URL, DEFAULT_EDGE_BIND, ENV_ACCOUNT_DB_PATH,
    ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API, ENV_CLERK_FRONTEND_API,
    ENV_CLERK_PUBLISHABLE_KEY, ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND,
    ENV_CONSOLE_SERVICE_URL, ENV_DATABASE_URL, ENV_DEV_AUTH_EMAIL, ENV_EDGE_BIND,
    ENV_INJECT_INCLUDE_USAGE, ENV_METER_POLL_INTERVAL_SECS, ENV_POOL_SYNC_INTERVAL_SECS,
    ENV_PUBLIC_BASE_URL, ENV_SERVICE_TOKEN_PROXY, ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS,
};
pub use error::AppError;

use ocp_edge_forward::{
    Forwarder, LocalValidate, MaterialMode, SharedKeyMaterial, StorageKeyMaterial, ValidateMode,
};
use ocp_edge_http::HttpServer;
use ocp_internal_client::RemoteValidate;

use crate::shared_storage::SharedStorage;
use crate::shared_upstream::SharedUpstream;

/// Concrete v1 storage port implementation shared by all feature services.
pub type ProductionStorage = SharedStorage;
/// Concrete v1 upstream provider port implementation.
pub(crate) type ProductionUpstream = SharedUpstream;
/// Concrete validation port: in-process or remote, selected at boot.
type ProductionValidator = ValidateMode<LocalValidate<ProductionStorage>, RemoteValidate>;
/// Concrete key-material port: storage-backed or sync-fed, selected at boot.
type ProductionMaterial = MaterialMode<StorageKeyMaterial<ProductionStorage>, SharedKeyMaterial>;
/// Concrete inference forwarding service.
pub(crate) type ProductionForwarder =
    Forwarder<ProductionUpstream, ProductionValidator, ProductionMaterial>;
/// Concrete inference HTTP edge.
pub type ProductionEdge = HttpServer;
