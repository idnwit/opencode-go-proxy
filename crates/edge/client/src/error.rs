//! Client-side failures of the `/proxy/` service API.
//!
//! Errors never carry the service token, key material, or hashes; the stable
//! `code()` string is the only operator-facing detail.

/// Failure of one inter-service call.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClientError {
    /// The service could not be reached or did not answer in time.
    Unreachable,
    /// The service answered a non-success status.
    UnexpectedStatus,
    /// The response body did not match the wire contract.
    MalformedResponse,
    /// The configured base URL is invalid.
    InvalidConfig,
}

impl ClientError {
    /// Returns the stable error code for logs.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unreachable => "console_service_unreachable",
            Self::UnexpectedStatus => "console_service_unexpected_status",
            Self::MalformedResponse => "console_service_malformed_response",
            Self::InvalidConfig => "console_service_invalid_config",
        }
    }
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ClientError {}
