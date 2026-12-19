//! The inter-service credential type.
//!
//! `docs/specs/core/06-account-service.md` inter-service authentication:
//! every inter-service call carries a static bearer service token of at
//! least 32 characters, compared in constant time. Both sides of the
//! internal contract need the type — the console service to verify it, the
//! proxy client to present it. Service tokens never appear in logs, error
//! bodies, or metrics labels.

/// Minimum service-token length in characters per the inter-service spec.
pub(crate) const MIN_SERVICE_TOKEN_LEN: usize = 32;

/// A configured inter-service bearer token.
///
/// Secret type: `Debug` is redacted and `Display` is never implemented.
#[derive(Clone, Eq, PartialEq)]
pub struct ServiceToken {
    value: String,
}

/// Service-token configuration failure.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ServiceTokenError {
    /// The configured token is shorter than 32 characters.
    TooShort,
}

impl ServiceTokenError {
    /// Returns the stable error code used at boundaries.
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::TooShort => "service_token_too_short",
        }
    }
}

impl std::fmt::Display for ServiceTokenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for ServiceTokenError {}

impl ServiceToken {
    /// Creates a validated service token; rejects values under 32 characters.
    pub fn new(value: impl Into<String>) -> Result<Self, ServiceTokenError> {
        let value = value.into();
        if value.len() < MIN_SERVICE_TOKEN_LEN {
            return Err(ServiceTokenError::TooShort);
        }
        Ok(Self { value })
    }

    /// Returns the plaintext for presentation in the `Authorization` header
    /// of inter-service calls only.
    pub fn expose(&self) -> &str {
        &self.value
    }

    /// Returns the token bytes for constant-time comparison only.
    pub(crate) fn as_bytes(&self) -> &[u8] {
        self.value.as_bytes()
    }

    /// Returns whether `presented` byte-matches this token in constant time.
    pub fn matches(&self, presented: &str) -> bool {
        constant_time_eq(self.as_bytes(), presented.as_bytes())
    }
}

impl std::fmt::Debug for ServiceToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServiceToken(<redacted>)")
    }
}

/// Constant-time byte equality for credential comparison.
///
/// Lengths leak deliberately — the token shape is not secret — but the
/// comparison never short-circuits on content, so timing does not reveal
/// the matching prefix length.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_tokens_under_32_chars() {
        for len in [0usize, 1, 31] {
            let result = ServiceToken::new("x".repeat(len));
            assert_eq!(
                result.err(),
                Some(ServiceTokenError::TooShort),
                "case=len-{len}"
            );
        }
    }

    #[test]
    fn accepts_32_chars_and_matches_constant_time() {
        let token = ServiceToken::new("x".repeat(32)).unwrap();
        assert!(token.matches(&"x".repeat(32)), "case=match");
        assert!(!token.matches(&"x".repeat(31)), "case=shorter");
        assert!(!token.matches(&"y".repeat(32)), "case=content");
    }

    #[test]
    fn debug_is_redacted() {
        let token = ServiceToken::new("z".repeat(32)).unwrap();
        let debug = format!("{token:?}");
        assert!(!debug.contains('z'), "case=redaction got={debug}");
    }
}
