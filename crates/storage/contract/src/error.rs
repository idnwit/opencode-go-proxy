//! Backend-independent storage failures.

/// Backend-independent storage failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StorageError {
    /// The storage backend is unavailable or its owner stopped.
    Unavailable,
    /// A uniqueness or state precondition conflicted.
    Conflict,
    /// The requested entity does not exist.
    NotFound,
    /// Input violates the storage contract.
    InvalidInput,
}

impl StorageError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Unavailable => "storage_unavailable",
            Self::Conflict => "storage_conflict",
            Self::NotFound => "storage_not_found",
            Self::InvalidInput => "invalid_storage_input",
        }
    }
}
