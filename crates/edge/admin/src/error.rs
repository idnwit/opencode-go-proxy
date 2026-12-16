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
    /// The path exists but not for this method.
    MethodNotAllowed,
    /// The storage backend is unavailable.
    BackendUnavailable,
    /// Persistence succeeded but the runtime pool rejected the mutation.
    RuntimePropagation,
}

impl AdminError {
    /// Returns the stable error code used on the wire.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) => "invalid_admin_input",
            Self::NotFound(_) => "admin_not_found",
            Self::Conflict(_) => "admin_conflict",
            Self::MethodNotAllowed => "admin_method_not_allowed",
            Self::BackendUnavailable => "admin_backend_unavailable",
            Self::RuntimePropagation => "admin_runtime_propagation_failed",
        }
    }

    /// Returns the client-safe message.
    pub fn message(&self) -> String {
        match self {
            Self::InvalidInput(detail) => format!("invalid input: {detail}"),
            Self::NotFound(entity) => format!("{entity} not found"),
            Self::Conflict(detail) => format!("conflict: {detail}"),
            Self::MethodNotAllowed => "method not allowed on this admin path".to_owned(),
            Self::BackendUnavailable => "storage backend unavailable".to_owned(),
            Self::RuntimePropagation => {
                "runtime pool rejected the change after persistence succeeded".to_owned()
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
            Self::MethodNotAllowed => 405,
            Self::BackendUnavailable => 500,
            Self::RuntimePropagation => 500,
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
