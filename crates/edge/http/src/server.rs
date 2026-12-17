//! The HTTP server shell: bind, serve, lifecycle errors.

use std::sync::Arc;

use axum::Router;
use ocp_edge_api::{InferenceExchange, InferenceHandler};

use crate::routes::inference_router;
use crate::types::{HttpConfig, HttpError};

/// HTTP server for inference endpoints.
///
/// Construction takes the inference router; composition roots that also wire
/// admin routes merge them into one `Router` first, so this server never
/// needs to know the admin contract.
pub struct HttpServer {
    config: HttpConfig,
    router: Router,
}

impl HttpServer {
    /// Creates the transport around the merged application router.
    pub fn new(config: HttpConfig, router: Router) -> Self {
        Self { config, router }
    }

    /// Creates the transport serving inference routes only.
    pub fn inference_only<H>(config: HttpConfig, handler: Arc<H>) -> Self
    where
        H: InferenceHandler + Send + Sync + 'static,
        H::Exchange: InferenceExchange + Send + 'static,
    {
        Self::new(config, inference_router(handler))
    }

    /// Returns listener configuration.
    pub fn config(&self) -> &HttpConfig {
        &self.config
    }

    /// Returns a clone of the application router for merging or testing.
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Serves HTTP until shutdown.
    pub async fn serve(self) -> Result<(), HttpError> {
        let listener = tokio::net::TcpListener::bind(self.config.bind())
            .await
            .map_err(|error| {
                tracing::warn!(%error, "edge http listener bind failed");
                HttpError::ListenFailed
            })?;
        tracing::info!(bind = self.config.bind(), "edge http serving");
        axum::serve(listener, self.router).await.map_err(|error| {
            tracing::warn!(%error, "edge http transport failed");
            HttpError::TransportFailed
        })
    }
}
