//! Transport-level types: listener configuration, erased service boundary,
//! and lifecycle errors.

use std::pin::Pin;
use std::sync::Arc;

use futures_util::Stream;
use ocp_edge_api::InferenceResponseHead;

/// The type-erased inference open operation the transport drives.
///
/// Erasure happens in concrete composition code — the `erase_inference!`
/// macro — because `async fn` in the edge-api contracts yields futures whose
/// `Send`ness is only provable once the implementations are concrete.
pub type InferenceOpen = Arc<dyn Fn(ocp_edge_api::InferenceRequest) -> OpenFuture + Send + Sync>;

/// The boxed future of one open call.
pub type OpenFuture = Pin<
    Box<dyn std::future::Future<Output = Result<ErasedExchange, ocp_edge_api::ProxyError>> + Send>,
>;

/// A type-erased live exchange: response metadata plus the chunk stream.
///
/// The stream owns the concrete exchange; dropping the stream cancels the
/// exchange, which is how downstream disconnects reach upstream. Mid-stream
/// exchange failures surface as exactly one terminal `Err` item — never as
/// silent truncation — so the transport can abort the downstream body with a
/// genuine stream error instead of a clean-looking EOF.
pub struct ErasedExchange {
    head: InferenceResponseHead,
    stream: Pin<Box<dyn Stream<Item = Result<Vec<u8>, ocp_edge_api::ProxyError>> + Send>>,
}

impl ErasedExchange {
    /// Creates an erased exchange from its parts.
    pub fn new(
        head: InferenceResponseHead,
        stream: Pin<Box<dyn Stream<Item = Result<Vec<u8>, ocp_edge_api::ProxyError>> + Send>>,
    ) -> Self {
        Self { head, stream }
    }

    /// Returns response metadata.
    pub fn head(&self) -> &InferenceResponseHead {
        &self.head
    }

    /// Returns the owned chunk stream.
    pub fn into_stream(
        self,
    ) -> Pin<Box<dyn Stream<Item = Result<Vec<u8>, ocp_edge_api::ProxyError>> + Send>> {
        self.stream
    }
}

/// HTTP listener configuration for the edge transport.
pub struct HttpConfig {
    bind: String,
}

impl HttpConfig {
    /// Creates validated listener configuration.
    pub fn new(bind: impl Into<String>) -> Result<Self, HttpError> {
        let bind = bind.into();
        if bind.parse::<std::net::SocketAddr>().is_err() {
            return Err(HttpError::InvalidBindAddress);
        }
        Ok(Self { bind })
    }

    /// Returns the configured bind address.
    pub fn bind(&self) -> &str {
        &self.bind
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
