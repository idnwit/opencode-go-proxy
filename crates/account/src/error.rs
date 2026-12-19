//! Account-service boundary failures.
//!
//! Every error carries a stable `code()`; secrets never appear in messages.

use ocp_storage_contract::StorageError;

/// Account-service failures surfaced at HTTP boundaries.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AccountError {
    /// The storage backend failed.
    Storage,
    /// Input failed boundary validation.
    InvalidInput(&'static str),
}

impl AccountError {
    /// Returns the stable error code used at boundaries.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::Storage => "account_storage_failure",
            Self::InvalidInput(_) => "invalid_account_input",
        }
    }
}

impl From<StorageError> for AccountError {
    fn from(error: StorageError) -> Self {
        tracing::warn!(
            code = error.code(),
            "storage port failed in console service"
        );
        Self::Storage
    }
}

impl std::fmt::Display for AccountError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for AccountError {}
