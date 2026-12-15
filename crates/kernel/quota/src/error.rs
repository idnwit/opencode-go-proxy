use std::error::Error;
use std::fmt;

/// Validation failures in the quota model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QuotaError {
    /// A model id is empty or otherwise invalid.
    InvalidModelId,
    /// The quota period is not exactly one aligned UTC calendar month.
    InvalidPeriod,
}

impl QuotaError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidModelId => "invalid_model_id",
            Self::InvalidPeriod => "invalid_quota_period",
        }
    }
}

impl fmt::Display for QuotaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidModelId => f.write_str(
                "model id must be non-empty and free of whitespace and control characters",
            ),
            Self::InvalidPeriod => {
                f.write_str("quota period must span exactly one aligned UTC calendar month")
            }
        }
    }
}

impl Error for QuotaError {}
