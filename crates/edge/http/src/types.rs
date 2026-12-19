//! Transport-level types: listener configuration and lifecycle errors.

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
