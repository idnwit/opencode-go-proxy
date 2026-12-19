//! The HTTP server shell: bind, serve, lifecycle errors.

use axum::Router;

use crate::types::HttpConfig;

/// HTTP server for inference endpoints.
///
/// Construction takes the inference router; composition roots merge any
/// extra routes into one `Router` first, so this server never needs to know
/// other surfaces. The bind configuration is owned by the serving call site.
pub struct HttpServer {
    router: Router,
}

impl HttpServer {
    /// Creates the transport around the merged application router.
    pub fn new(_config: HttpConfig, router: Router) -> Self {
        Self { router }
    }

    /// Returns a clone of the application router for merging or testing.
    pub fn router(&self) -> Router {
        self.router.clone()
    }
}
