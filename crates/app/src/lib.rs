#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod admin_edge;
mod compose;
mod compose_account;
mod compose_console;
mod compose_proxy;
mod config;
mod env;
mod error;
mod meter_poll;
mod pool;
mod pool_sync;
mod serve;
mod shared_storage;
mod shared_upstream;
mod system;
mod thin_ops;
mod validate;

pub use compose::{AppServices, build};
pub use compose_account::{
    AccountBinConfig, AccountServices, DEFAULT_ACCOUNT_DB_PATH, ENV_ACCOUNT_DB_PATH, build_account,
    run_account,
};
pub use compose_console::{ConsoleBinConfig, ConsoleServices, build_console, run_console};
pub use compose_proxy::{ProxyBinConfig, ProxyServices, build_proxy, run_proxy};
pub use config::{
    AppConfig, ConsoleAuth, ENV_ADMIN_KEYS, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API,
    ENV_CLERK_FRONTEND_API, ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND,
    ENV_DEV_AUTH_EMAIL, ENV_EDGE_BIND, ENV_INJECT_INCLUDE_USAGE, ENV_PUBLIC_BASE_URL,
    ENV_UPSTREAM_BASE_URL, ENV_UPSTREAM_KEYS, ENV_USER_AGENT,
};
pub use error::AppError;
pub use serve::run;

use ocp_edge_admin::AdminService;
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
pub type ProductionUpstream = SharedUpstream;
/// Concrete validation port: in-process or remote, selected at boot.
pub type ProductionValidator = ValidateMode<LocalValidate<ProductionStorage>, RemoteValidate>;
/// Concrete key-material port: storage-backed or sync-fed, selected at boot.
pub type ProductionMaterial =
    MaterialMode<StorageKeyMaterial<ProductionStorage>, SharedKeyMaterial>;
/// Concrete inference forwarding service.
pub type ProductionForwarder =
    Forwarder<ProductionUpstream, ProductionValidator, ProductionMaterial>;
/// Concrete machine admin service.
pub type ProductionAdmin = AdminService<ProductionStorage>;
/// Concrete inference and admin HTTP edge.
pub type ProductionEdge = HttpServer;
