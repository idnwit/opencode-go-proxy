#![doc = include_str!("../README.md")]

use ocp_edge_api::{AdminHandler, InferenceHandler};

/// HTTP listener configuration for the edge transport.
pub struct HttpConfig {
    bind: String,
}

impl HttpConfig {
    /// Creates validated listener configuration.
    pub fn new(bind: impl Into<String>) -> Result<Self, HttpError> {
        let _ = bind;
        todo!()
    }

    /// Returns the configured bind address.
    pub fn bind(&self) -> &str {
        &self.bind
    }
}

/// HTTP server shell for inference and admin endpoints.
pub struct HttpServer<F, A>
where
    F: InferenceHandler,
    A: AdminHandler,
{
    inference: F,
    admin: A,
    config: HttpConfig,
}

impl<F, A> HttpServer<F, A>
where
    F: InferenceHandler,
    A: AdminHandler,
{
    /// Creates the transport around service ports supplied by the composition root.
    pub fn new(inference: F, admin: A, config: HttpConfig) -> Self {
        Self {
            inference,
            admin,
            config,
        }
    }

    /// Returns the inference handler.
    pub fn inference(&self) -> &F {
        &self.inference
    }
    /// Returns the admin handler.
    pub fn admin(&self) -> &A {
        &self.admin
    }
    /// Returns listener configuration.
    pub fn config(&self) -> &HttpConfig {
        &self.config
    }

    /// Serves HTTP until shutdown.
    pub async fn serve(self) -> Result<(), HttpError> {
        todo!()
    }
}

/// HTTP transport startup and lifecycle failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HttpError {
    /// The bind address is invalid.
    InvalidBindAddress,
    /// The listener could not bind or serve.
    ListenFailed,
    /// The server shut down after an internal transport failure.
    TransportFailed,
}

impl HttpError {
    /// Returns the stable error class used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidBindAddress => "invalid_http_bind_address",
            Self::ListenFailed => "http_listen_failed",
            Self::TransportFailed => "http_transport_failed",
        }
    }
}
