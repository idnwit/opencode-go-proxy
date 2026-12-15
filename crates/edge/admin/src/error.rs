//! Admin operation failures with stable wire codes and HTTP status mapping.

use ocp_storage_contract::StorageError;

/// Machine-admin operation failures.
///
/// Errors never carry secrets: messages name entities by opaque id only.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AdminError {
    /// Input failed boundary validation.
    InvalidInput(&'static str),
    /// The requested entity does not exist.
    NotFound(&'static str),
    /// A uniqueness or state precondition conflicted.
    Conflict(&'static str),
    /// The storage backend is unavailable.
    BackendUnavailable,
    /// The storage ports do not expose the data this operation needs.
    ///
    /// `docs/specs/core/05-admin-api.md` lists user listing and member
    /// enable/disable endpoints, but the v1 storage contract has no member
    /// read or listing port. The gap is explicit rather than silent.
    UnsupportedByStorage(&'static str),
}

impl AdminError {
    /// Returns the stable error code used on the wire.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_admin_input",
            Self::NotFound(_) => "admin_not_found",
            Self::Conflict(_) => "admin_conflict",
            Self::BackendUnavailable => "admin_backend_unavailable",
            Self::UnsupportedByStorage(_) => "admin_unsupported_operation",
        }
    }

    /// Returns the client-safe message.
    pub fn message(&self) -> String {
        match self {
            Self::InvalidInput(detail) => format!("invalid input: {detail}"),
            Self::NotFound(entity) => format!("{entity} not found"),
            Self::Conflict(detail) => format!("conflict: {detail}"),
            Self::BackendUnavailable => "storage backend unavailable".to_owned(),
            Self::UnsupportedByStorage(detail) => {
                format!("operation unsupported by the v1 storage port: {detail}")
            }
        }
    }

    /// Returns the HTTP status for the wire mapping.
    ///
    /// `docs/specs/core/05-admin-api.md` rule: validation failures return 400.
    pub fn status(&self) -> u16 {
        match self {
            Self::InvalidInput(_) => 400,
            Self::NotFound(_) => 404,
            Self::Conflict(_) => 409,
            Self::BackendUnavailable => 500,
            Self::UnsupportedByStorage(_) => 501,
        }
    }
}

impl From<StorageError> for AdminError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Unavailable => Self::BackendUnavailable,
            StorageError::Conflict => Self::Conflict("storage conflict"),
            StorageError::NotFound => Self::NotFound("entity"),
            StorageError::InvalidInput => Self::InvalidInput("storage rejected input"),
        }
    }
}
