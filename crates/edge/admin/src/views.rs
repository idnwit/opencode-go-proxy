//! Operator-facing view types for admin responses.

use std::fmt;

use ocp_kernel_accounts::{DownstreamKeyId, DownstreamToken, PlaintextToken, TokenStatus, UserId};
use ocp_kernel_keypool::KeyId;

/// The only admin response object that may carry token plaintext.
///
/// Plaintext is returned exactly once at creation
/// (`docs/specs/core/03-accounts.md` rule 2) and never persisted.
pub struct TokenCreation {
    metadata: DownstreamToken,
    plaintext: PlaintextToken,
}

impl TokenCreation {
    /// Creates a one-time token creation result.
    pub(crate) fn new(metadata: DownstreamToken, plaintext: PlaintextToken) -> Self {
        Self {
            metadata,
            plaintext,
        }
    }

    /// Returns persistent token metadata.
    pub fn metadata(&self) -> &DownstreamToken {
        &self.metadata
    }
    /// Returns plaintext for the single creation reveal.
    pub fn plaintext(&self) -> &PlaintextToken {
        &self.plaintext
    }
}

impl fmt::Debug for TokenCreation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenCreation")
            .field("id", &self.metadata.id().as_str())
            .field("plaintext", &"<redacted>")
            .finish()
    }
}

/// Operator-facing downstream key listing row; never carries key material.
///
/// Only the SHA-256 hash is persisted, so the plaintext tail is unrecoverable
/// after creation; the masked form is the constant `ocp_…` prefix. Metadata —
/// not secret material — distinguishes rows.
pub struct DownstreamKeyView {
    id: DownstreamKeyId,
    owner: UserId,
    name: String,
    status: TokenStatus,
    created_at_unix: u64,
    last_used_at_unix: Option<u64>,
}

impl DownstreamKeyView {
    /// Creates one masked listing row from stored metadata.
    pub(crate) fn new(
        id: DownstreamKeyId,
        owner: UserId,
        name: String,
        status: TokenStatus,
        created_at_unix: u64,
        last_used_at_unix: Option<u64>,
    ) -> Self {
        Self {
            id,
            owner,
            name,
            status,
            created_at_unix,
            last_used_at_unix,
        }
    }

    /// Returns the opaque key id.
    pub fn id(&self) -> &DownstreamKeyId {
        &self.id
    }
    /// Returns the owner id.
    pub fn owner(&self) -> &UserId {
        &self.owner
    }
    /// Returns the member-chosen name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Returns the lifecycle state.
    pub fn status(&self) -> TokenStatus {
        self.status
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
    /// Returns last-use time when known.
    pub fn last_used_at_unix(&self) -> Option<u64> {
        self.last_used_at_unix
    }
    /// Returns the constant masked display prefix.
    pub fn masked(&self) -> &'static str {
        "ocp_…"
    }
}

/// Operator-facing upstream key row; never carries key material.
#[derive(Debug)]
pub struct UpstreamKeyView {
    id: KeyId,
    enabled: bool,
    created_at_unix: u64,
}

impl UpstreamKeyView {
    /// Creates one upstream key row.
    pub(crate) fn new(id: KeyId, enabled: bool, created_at_unix: u64) -> Self {
        Self {
            id,
            enabled,
            created_at_unix,
        }
    }

    /// Returns the opaque key id.
    pub fn id(&self) -> &KeyId {
        &self.id
    }
    /// Returns operator enablement.
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
}
