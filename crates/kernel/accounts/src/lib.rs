#![doc = include_str!("../README.md")]

use std::fmt;

use ocp_kernel_quota::QuotaPolicy;

macro_rules! opaque_id {
    ($name:ident, $doc:literal) => {
        #[doc = $doc]
        #[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
        pub struct $name {
            value: String,
        }

        impl $name {
            /// Creates an opaque identifier.
            pub fn new(value: impl Into<String>) -> Self {
                Self {
                    value: value.into(),
                }
            }

            /// Returns the opaque identifier.
            pub fn as_str(&self) -> &str {
                &self.value
            }
        }
    };
}

opaque_id!(UserId, "An opaque internal member id.");
opaque_id!(DownstreamKeyId, "An opaque downstream key id.");
opaque_id!(TeamId, "An opaque team id.");

/// Console and operator role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// Self-service member.
    Member,
    /// Fleet administrator.
    Admin,
}

/// A member-chosen token name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TokenName {
    value: String,
}

impl TokenName {
    /// Creates a validated token name of 1–64 characters.
    pub fn new(value: impl Into<String>) -> Result<Self, AccountError> {
        let _ = value;
        todo!()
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
        let _ = value;
        todo!()
    }

    /// Returns plaintext for the single creation reveal or upstream authentication comparison.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for PlaintextToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlaintextToken(<redacted>)")
    }
}

/// Returns whether a string has the downstream token wire shape.
pub fn valid_token_shape(value: &str) -> bool {
    let _ = value;
    todo!()
}

/// Hashes a plaintext token for persistent comparison.
pub fn hash_token(token: &PlaintextToken) -> TokenHash {
    let _ = token;
    todo!()
}

/// Token lifecycle state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenStatus {
    /// Authenticates inference requests.
    Active,
    /// Rejects new requests immediately.
    Revoked,
}

/// A tenant member provisioned from console identity.
pub struct Member {
    id: UserId,
    clerk_subject: String,
    email: String,
    display_name: String,
    role: Role,
    enabled: bool,
    private_policy: Option<QuotaPolicy>,
}

impl Member {
    /// Creates a validated member aggregate.
    pub fn new(
        id: UserId,
        clerk_subject: String,
        email: String,
        display_name: String,
        role: Role,
        enabled: bool,
        private_policy: Option<QuotaPolicy>,
    ) -> Result<Self, AccountError> {
        let _ = (
            id,
            clerk_subject,
            email,
            display_name,
            role,
            enabled,
            private_policy,
        );
        todo!()
    }

    /// Returns the member id.
    pub fn id(&self) -> &UserId {
        &self.id
    }
    /// Returns the Clerk subject.
    pub fn clerk_subject(&self) -> &str {
        &self.clerk_subject
    }
    /// Returns the verified email.
    pub fn email(&self) -> &str {
        &self.email
    }
    /// Returns the display name.
    pub fn display_name(&self) -> &str {
        &self.display_name
    }
    /// Returns the local role.
    pub fn role(&self) -> Role {
        self.role
    }
    /// Returns whether inference is enabled.
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    /// Returns the member's private quota policy.
    pub fn private_policy(&self) -> Option<&QuotaPolicy> {
        self.private_policy.as_ref()
    }
}

/// Metadata for one downstream token; plaintext is never stored here.
pub struct DownstreamToken {
    id: DownstreamKeyId,
    owner: UserId,
    name: TokenName,
    hash: TokenHash,
    status: TokenStatus,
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
            created_at_unix,
            last_used_at_unix,
        }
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
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
    /// Returns last-use time when known.
    pub fn last_used_at_unix(&self) -> Option<u64> {
        self.last_used_at_unix
    }
}

/// A team whose policy is allocated face-value to every member.
pub struct Team {
    id: TeamId,
    name: String,
    policy: QuotaPolicy,
    created_at_unix: u64,
}

impl Team {
    /// Creates a validated team aggregate.
    pub fn new(
        id: TeamId,
        name: String,
        policy: QuotaPolicy,
        created_at_unix: u64,
    ) -> Result<Self, AccountError> {
        let _ = (id, name, policy, created_at_unix);
        todo!()
    }

    /// Returns the team id.
    pub fn id(&self) -> &TeamId {
        &self.id
    }
    /// Returns the unique team name.
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Returns the per-member allocation policy.
    pub fn policy(&self) -> &QuotaPolicy {
        &self.policy
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
}

/// Bare membership in one team.
pub struct TeamMembership {
    team_id: TeamId,
    user_id: UserId,
    created_at_unix: u64,
}

impl TeamMembership {
    /// Creates a bare membership.
    pub fn new(team_id: TeamId, user_id: UserId, created_at_unix: u64) -> Self {
        Self {
            team_id,
            user_id,
            created_at_unix,
        }
    }

    /// Returns the team id.
    pub fn team_id(&self) -> &TeamId {
        &self.team_id
    }
    /// Returns the member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
}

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
