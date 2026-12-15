use std::error::Error;
use std::fmt;

/// Account invariant failures.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AccountError {
    /// A token does not match the required wire shape.
    InvalidTokenShape,
    /// A token or team name is empty or too long.
    InvalidName,
    /// An email address or display identity is invalid.
    InvalidIdentity,
}

impl AccountError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidTokenShape => "invalid_token_shape",
            Self::InvalidName => "invalid_account_name",
            Self::InvalidIdentity => "invalid_account_identity",
        }
    }
}

impl fmt::Display for AccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidTokenShape => f.write_str(
                "downstream token must be `ocp_` followed by 32 lowercase alphanumeric characters",
            ),
            Self::InvalidName => f.write_str("name must be 1–64 characters"),
            Self::InvalidIdentity => {
                f.write_str("clerk subject, email, and display name must be non-empty")
            }
        }
    }
}

impl Error for AccountError {}
