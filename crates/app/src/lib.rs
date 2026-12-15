#![doc = include_str!("../README.md")]

use ocp_console_clerk::{ClerkClient, ClerkConfig};
use ocp_console_web::{ConsoleWeb, WebConfig};
use ocp_edge_admin::AdminService;
use ocp_edge_forward::Forwarder;
use ocp_edge_http::{HttpConfig, HttpServer};
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::UpstreamClient;
use ocp_upstream_opencode_go::{OpenCodeGoClient, OpenCodeGoConfig};

/// Concrete v1 storage adapter.
pub type ProductionStorage = InMemoryStorage;
/// Concrete v1 upstream provider adapter.
pub type ProductionUpstream = OpenCodeGoClient;
/// Concrete inference forwarding service.
pub type ProductionForwarder = Forwarder<ProductionUpstream, ProductionStorage>;
/// Concrete machine admin service.
pub type ProductionAdmin = AdminService<ProductionStorage>;
/// Concrete inference and admin HTTP edge.
///
/// The edge transport is type-erased at the composition boundary (see
/// `ocp-edge-http` docs): composition glues concrete services with the
/// `erase_inference!` macro, so the server type carries no generics.
pub type ProductionEdge = HttpServer;
/// Concrete server-rendered console.
pub type ProductionConsole = ConsoleWeb<ProductionStorage, ProductionUpstream, ClerkClient>;

/// Static application configuration owned by the composition root.
pub struct AppConfig {
    edge_http: HttpConfig,
    console_web: WebConfig,
    upstream: OpenCodeGoConfig,
    clerk: ClerkConfig,
}

impl AppConfig {
    /// Creates application configuration from already validated subsystem configuration.
    pub fn new(
        edge_http: HttpConfig,
        console_web: WebConfig,
        upstream: OpenCodeGoConfig,
        clerk: ClerkConfig,
    ) -> Self {
        Self {
            edge_http,
            console_web,
            upstream,
            clerk,
        }
    }

    /// Loads and validates process configuration.
    pub fn from_env() -> Result<Self, AppError> {
        todo!()
    }

    /// Returns edge HTTP configuration.
    pub fn edge_http(&self) -> &HttpConfig {
        &self.edge_http
    }
    /// Returns console HTTP configuration.
    pub fn console_web(&self) -> &WebConfig {
        &self.console_web
    }
    /// Returns upstream adapter configuration.
    pub fn upstream(&self) -> &OpenCodeGoConfig {
        &self.upstream
    }
    /// Returns Clerk adapter configuration.
    pub fn clerk(&self) -> &ClerkConfig {
        &self.clerk
    }
}

/// Fully wired application services before serving starts.
pub struct AppServices {
    edge: ProductionEdge,
    console: ProductionConsole,
}

impl AppServices {
    /// Creates wired services from concrete adapters chosen by this composition root.
    pub fn new(edge: ProductionEdge, console: ProductionConsole) -> Self {
        Self { edge, console }
    }

    /// Returns the inference and admin edge server.
    pub fn edge(&self) -> &ProductionEdge {
        &self.edge
    }
    /// Returns the console server.
    pub fn console(&self) -> &ProductionConsole {
        &self.console
    }
}

/// Builds concrete adapters and feature services without serving them.
pub fn build(config: &AppConfig) -> Result<AppServices, AppError> {
    assert_storage_ports::<ProductionStorage>();
    assert_upstream_port::<ProductionUpstream>();
    let _ = config;
    todo!()
}

fn assert_storage_ports<T>()
where
    T: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
}

fn assert_upstream_port<T: UpstreamClient>() {}

/// Runs the proxy until shutdown.
pub async fn run(config: AppConfig) -> Result<(), AppError> {
    let _ = config;
    todo!()
}

/// Composition-root failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AppError {
    /// Required configuration is absent or invalid.
    Config,
    /// A concrete adapter could not be constructed.
    Adapter,
    /// A server failed while running.
    Serve,
}

impl AppError {
    /// Returns the stable error class used at process exit.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config => "invalid_app_config",
            Self::Adapter => "adapter_construction_failed",
            Self::Serve => "serve_failed",
        }
    }
}
