#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod admin_edge;
mod compose;
mod config;
mod env;
mod error;
mod pool;
mod serve;
mod shared_storage;
mod shared_upstream;
mod system;
mod validate;

pub use compose::{AppServices, build};
pub use config::{
    AppConfig, ENV_ADMIN_KEYS, ENV_BOOTSTRAP_ADMIN_EMAILS, ENV_CLERK_BACKEND_API,
    ENV_CLERK_FRONTEND_API, ENV_CLERK_SECRET_KEY, ENV_CLERK_SIGN_IN_URL, ENV_CONSOLE_BIND,
    ENV_EDGE_BIND, ENV_INJECT_INCLUDE_USAGE, ENV_PUBLIC_BASE_URL, ENV_UPSTREAM_BASE_URL,
    ENV_UPSTREAM_KEYS, ENV_USER_AGENT,
};
pub use error::AppError;
pub use serve::run;

use ocp_console_clerk::ClerkClient;
use ocp_console_web::ConsoleWeb;
use ocp_edge_admin::AdminService;
use ocp_edge_forward::Forwarder;
use ocp_edge_http::HttpServer;

use crate::shared_storage::SharedStorage;
use crate::shared_upstream::SharedUpstream;

/// Concrete v1 storage port implementation shared by all feature services.
pub type ProductionStorage = SharedStorage;
/// Concrete v1 upstream provider port implementation.
pub type ProductionUpstream = SharedUpstream;
/// Concrete inference forwarding service.
pub type ProductionForwarder = Forwarder<ProductionUpstream, ProductionStorage>;
/// Concrete machine admin service.
pub type ProductionAdmin = AdminService<ProductionStorage>;
/// Concrete inference and admin HTTP edge.
pub type ProductionEdge = HttpServer;
/// Concrete server-rendered console before type erasure into route operations.
pub type ProductionConsole = ConsoleWeb<ProductionStorage, ProductionUpstream, ClerkClient>;
