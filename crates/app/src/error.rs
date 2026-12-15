//! Composition-root error type and stable process-exit classes.

use std::fmt;

/// Composition-root failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AppError {
    /// Required configuration is absent or invalid; the payload is a static,
    /// secret-free explanation.
    Config(&'static str),
    /// A concrete adapter could not be constructed.
    Adapter(&'static str),
    /// A server failed while running.
    Serve(&'static str),
}

impl AppError {
    /// Returns the stable error class used at process exit.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Config(_) => "invalid_app_config",
            Self::Adapter(_) => "adapter_construction_failed",
            Self::Serve(_) => "serve_failed",
        }
    }

    /// Returns the static secret-free detail.
    pub fn detail(&self) -> &'static str {
        match self {
            Self::Config(detail) | Self::Adapter(detail) | Self::Serve(detail) => detail,
        }
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code(), self.detail())
    }
}

impl std::error::Error for AppError {}
