//! Wire validation failures. Constructors and deserializers reject shapes the
//! contract forbids; the stable code is what boundary logs carry.

/// Wire type validation failure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WireError {
    /// The key hash is not exactly 32 bytes or not 64 lowercase hex characters.
    InvalidKeyHash,
    /// A meter percent is above 100.
    InvalidMeterPercent,
}

impl WireError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidKeyHash => "invalid_key_hash",
            Self::InvalidMeterPercent => "invalid_meter_percent",
        }
    }
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for WireError {}
