use std::fmt;

use sha2::Digest;

use crate::{AccountError, DownstreamKeyId, UserId};

/// A member-chosen token name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenName {
    value: String,
}

impl TokenName {
    /// Creates a validated token name of 1–64 characters.
    pub fn new(value: impl Into<String>) -> Result<Self, AccountError> {
        let value = value.into();
        let len = value.chars().count();
        if (1..=64).contains(&len) {
            Ok(Self { value })
        } else {
            Err(AccountError::InvalidName)
        }
    }

    /// Returns the token name.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

/// The SHA-256 digest of a downstream token.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct TokenHash {
    bytes: [u8; 32],
}

impl TokenHash {
    /// Creates a digest wrapper from exactly 32 bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self { bytes }
    }

    /// Returns the digest bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }

    /// Compares two digests in constant time, as authentication requires.
    pub fn constant_time_eq(&self, other: &TokenHash) -> bool {
        let mut diff = 0u8;
        for (a, b) in self.bytes.iter().zip(other.bytes.iter()) {
            diff |= a ^ b;
        }
        diff == 0
    }
}

impl fmt::Debug for TokenHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TokenHash(<redacted>)")
    }
}

/// A plaintext downstream token valid only for the creation response and hashing input.
pub struct PlaintextToken {
    value: String,
}

impl PlaintextToken {
    /// Creates a plaintext token wrapper after validating the `ocp_` token shape.
    pub fn new(value: impl Into<String>) -> Result<Self, AccountError> {
        let value = value.into();
        if valid_token_shape(&value) {
            Ok(Self { value })
        } else {
            Err(AccountError::InvalidTokenShape)
        }
    }

    /// Returns plaintext for the single creation reveal or upstream authentication comparison.
    pub fn expose(&self) -> &str {
        &self.value
    }

    /// Returns the masked display form used in token listings: `ocp_…` plus
    /// the last four characters. Plaintext is never shown after creation.
    pub fn masked_display(&self) -> String {
        let tail = &self.value[self.value.len() - 4..];
        format!("ocp_…{tail}")
    }
}

impl fmt::Debug for PlaintextToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlaintextToken(<redacted>)")
    }
}

/// Returns whether a string has the downstream token wire shape.
///
/// The shape is `ocp_` followed by exactly 32 lowercase alphanumeric characters.
pub fn valid_token_shape(value: &str) -> bool {
    let Some(body) = value.strip_prefix("ocp_") else {
        return false;
    };
    body.len() == 32
        && body
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Hashes a plaintext token for persistent comparison.
///
/// Only the SHA-256 hash of a key is ever persisted; plaintext is returned
/// once at creation and never stored.
pub fn hash_token(token: &PlaintextToken) -> TokenHash {
    let digest = sha2::Sha256::digest(token.value.as_bytes());
    let mut bytes = [0u8; 32];
    bytes.copy_from_slice(&digest);
    TokenHash::from_bytes(bytes)
}

/// Returns whether a plaintext token matches a persisted hash, comparing in
/// constant time.
pub fn verify_token(token: &PlaintextToken, hash: &TokenHash) -> bool {
    hash_token(token).constant_time_eq(hash)
}

/// Token lifecycle state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenStatus {
    /// Authenticates inference requests.
    Active,
    /// Rejects new requests immediately.
    Revoked,
}

/// Metadata for one downstream token; plaintext is never stored here.
pub struct DownstreamToken {
    id: DownstreamKeyId,
    owner: UserId,
    name: TokenName,
    hash: TokenHash,
    status: TokenStatus,
    trace_enabled: bool,
    created_at_unix: u64,
    last_used_at_unix: Option<u64>,
}

impl DownstreamToken {
    /// Creates token metadata from already validated parts.
    pub fn new(
        id: DownstreamKeyId,
        owner: UserId,
        name: TokenName,
        hash: TokenHash,
        status: TokenStatus,
        created_at_unix: u64,
        last_used_at_unix: Option<u64>,
    ) -> Self {
        Self {
            id,
            owner,
            name,
            hash,
            status,
            trace_enabled: false,
            created_at_unix,
            last_used_at_unix,
        }
    }

    /// Sets whether request tracing is enabled for this token.
    pub fn with_trace_enabled(mut self, enabled: bool) -> Self {
        self.trace_enabled = enabled;
        self
    }

    /// Returns the token id.
    pub fn id(&self) -> &DownstreamKeyId {
        &self.id
    }
    /// Returns the owner id.
    pub fn owner(&self) -> &UserId {
        &self.owner
    }
    /// Returns the token name.
    pub fn name(&self) -> &TokenName {
        &self.name
    }
    /// Returns the stored hash.
    pub fn hash(&self) -> &TokenHash {
        &self.hash
    }
    /// Returns the lifecycle state.
    pub fn status(&self) -> TokenStatus {
        self.status
    }
    /// Returns whether request tracing is enabled for this token.
    pub fn trace_enabled(&self) -> bool {
        self.trace_enabled
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
    /// Returns last-use time when known.
    pub fn last_used_at_unix(&self) -> Option<u64> {
        self.last_used_at_unix
    }
}
