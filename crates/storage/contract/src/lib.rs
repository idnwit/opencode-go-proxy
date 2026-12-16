#![doc = include_str!("../README.md")]

use std::fmt;

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Team, TeamId, TeamMembership, TokenHash, UserId,
};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;

/// Stored upstream key material, visible only inside the persistence boundary.
pub struct UpstreamKeySecret {
    value: String,
}

impl UpstreamKeySecret {
    /// Creates a redacting stored-secret wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns key material only for construction of the matching upstream client credential.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for UpstreamKeySecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UpstreamKeySecret(<redacted>)")
    }
}

/// Persistent upstream-key configuration; runtime cooldown state is not persisted.
pub struct StoredUpstreamKey {
    id: KeyId,
    secret: UpstreamKeySecret,
    enabled: bool,
    created_at_unix: u64,
    last_enabled_at_unix: u64,
}

impl StoredUpstreamKey {
    /// Creates a stored upstream-key record.
    ///
    /// A record created enabled treats creation as its initial enablement;
    /// a record created disabled has never been enabled (`0`).
    pub fn new(id: KeyId, secret: UpstreamKeySecret, enabled: bool, created_at_unix: u64) -> Self {
        Self {
            id,
            secret,
            enabled,
            created_at_unix,
            last_enabled_at_unix: if enabled { created_at_unix } else { 0 },
        }
    }

    /// Overrides the last-enablement instant when copying an existing record.
    pub fn with_last_enabled_at_unix(mut self, instant: u64) -> Self {
        self.last_enabled_at_unix = instant;
        self
    }

    /// Returns the opaque key id.
    pub fn id(&self) -> &KeyId {
        &self.id
    }
    /// Returns the stored credential.
    pub fn secret(&self) -> &UpstreamKeySecret {
        &self.secret
    }
    /// Returns operator enablement.
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
    /// Returns the most recent instant at which the key became enabled.
    ///
    /// Zero means the key has never been enabled. Disable operations do not
    /// overwrite this instant: invalid-credential latch recovery compares a
    /// proxy failure observation against the last *re-enable*, not against
    /// any later disable.
    pub fn last_enabled_at_unix(&self) -> u64 {
        self.last_enabled_at_unix
    }
}

/// Usage aggregation dimension.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UsageGroup {
    /// Group by internal member.
    User,
    /// Group by exact model id.
    Model,
    /// Group by endpoint protocol family.
    Protocol,
    /// Group by UTC day.
    Day,
}

/// A bounded usage query.
pub struct UsageQuery {
    user_id: Option<UserId>,
    from_unix_ms: u64,
    to_unix_ms: u64,
    group: UsageGroup,
}

impl UsageQuery {
    /// Creates a validated usage query.
    pub fn new(
        user_id: Option<UserId>,
        from_unix_ms: u64,
        to_unix_ms: u64,
        group: UsageGroup,
    ) -> Result<Self, StorageError> {
        if from_unix_ms >= to_unix_ms {
            return Err(StorageError::InvalidInput);
        }
        Ok(Self {
            user_id,
            from_unix_ms,
            to_unix_ms,
            group,
        })
    }

    /// Returns the optional member filter.
    pub fn user_id(&self) -> Option<&UserId> {
        self.user_id.as_ref()
    }
    /// Returns the inclusive start.
    pub fn from_unix_ms(&self) -> u64 {
        self.from_unix_ms
    }
    /// Returns the exclusive end.
    pub fn to_unix_ms(&self) -> u64 {
        self.to_unix_ms
    }
    /// Returns grouping.
    pub fn group(&self) -> UsageGroup {
        self.group
    }
}

/// One usage aggregate row.
pub struct UsageAggregate {
    group: String,
    requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cost_micro_usd: u64,
    allowance: u64,
}

impl UsageAggregate {
    /// Creates one aggregate row.
    pub fn new(
        group: String,
        requests: u64,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cost_micro_usd: u64,
        allowance: u64,
    ) -> Self {
        Self {
            group,
            requests,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cost_micro_usd,
            allowance,
        }
    }

    /// Returns the group key.
    pub fn group(&self) -> &str {
        &self.group
    }
    /// Returns request count.
    pub fn requests(&self) -> u64 {
        self.requests
    }
    /// Returns summed input tokens.
    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }
    /// Returns summed output tokens.
    pub fn output_tokens(&self) -> u64 {
        self.output_tokens
    }
    /// Returns summed cache-read tokens.
    pub fn cache_read_tokens(&self) -> u64 {
        self.cache_read_tokens
    }
    /// Returns summed micro-USD cost.
    pub fn cost_micro_usd(&self) -> u64 {
        self.cost_micro_usd
    }
    /// Returns summed upstream allowance.
    pub fn allowance(&self) -> u64 {
        self.allowance
    }
}

/// Account and token persistence port.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait AccountStore {
    /// Finds the enabled member and token metadata for one token hash.
    async fn find_token(
        &self,
        hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError>;
    /// Reads one member by id, including disabled members.
    async fn find_member(&self, id: &UserId) -> Result<Option<Member>, StorageError>;
    /// Lists all members in deterministic id order.
    async fn list_members(&self) -> Result<Vec<Member>, StorageError>;
    /// Creates or updates a member provisioned from console identity.
    ///
    /// Private quota policies have exactly one source of truth: the
    /// [`QuotaStore`] port. When the upserted member carries a private policy
    /// it syncs into that store as if set through it; a member carrying no
    /// policy leaves any existing policy unchanged, because provisioning
    /// upserts are unconditional and must never clear operator-set policies.
    /// Member reads always reflect the policy store, so the two views can
    /// never disagree.
    async fn upsert_member(&self, member: &Member) -> Result<(), StorageError>;
    /// Stores newly created token metadata.
    async fn create_token(&self, token: &DownstreamToken) -> Result<(), StorageError>;
    /// Revokes one token immediately for new requests.
    async fn revoke_token(&self, id: &DownstreamKeyId) -> Result<(), StorageError>;
    /// Lists one member's token metadata.
    async fn list_tokens(&self, owner: &UserId) -> Result<Vec<DownstreamToken>, StorageError>;
    /// Marks a token as used without storing key material.
    async fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> Result<(), StorageError>;
}

/// Append-only usage persistence port.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait UsageStore {
    /// Appends exactly one immutable usage record.
    async fn append_usage(&self, record: UsageRecord) -> Result<(), StorageError>;
    /// Reads aggregate rows for a bounded query.
    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError>;
    /// Reads one member's newest individual records, bounded by `limit`.
    async fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError>;
}

/// Quota-policy and team persistence port.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait QuotaStore {
    /// Reads one member's private policy. This port is the single source of
    /// truth for private policies; copies carried on member aggregates are
    /// write-time sync input only.
    async fn private_policy(&self, user: &UserId) -> Result<Option<QuotaPolicy>, StorageError>;
    /// Replaces one member's private policy.
    async fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), StorageError>;
    /// Reads the policies of every team one member belongs to.
    async fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<QuotaPolicy>, StorageError>;
    /// Creates or replaces a team and its allocation policy.
    async fn upsert_team(&self, team: &Team) -> Result<(), StorageError>;
    /// Reads one team by id.
    async fn find_team(&self, id: &TeamId) -> Result<Option<Team>, StorageError>;
    /// Lists all teams in deterministic id order.
    async fn list_teams(&self) -> Result<Vec<Team>, StorageError>;
    /// Creates or replaces bare team membership.
    async fn upsert_membership(&self, membership: &TeamMembership) -> Result<(), StorageError>;
    /// Removes one bare membership.
    async fn remove_membership(&self, team: &TeamId, user: &UserId) -> Result<(), StorageError>;
    /// Lists one member's team memberships in deterministic team-id order.
    async fn memberships_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<TeamMembership>, StorageError>;
    /// Lists one team's memberships in deterministic member-id order.
    async fn memberships_for_team(
        &self,
        team: &TeamId,
    ) -> Result<Vec<TeamMembership>, StorageError>;
}

/// Upstream-key persistence port.
#[allow(
    async_fn_in_trait,
    reason = "native async port traits are intentional workspace contracts"
)]
pub trait KeyPoolStore {
    /// Lists configured upstream keys in deterministic order.
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError>;
    /// Creates or replaces one upstream key record.
    ///
    /// Key material is unique across the pool: storing a secret already held
    /// under a different id fails with [`StorageError::Conflict`], atomically
    /// with the write. Re-upserting the same id replaces the record, keeping
    /// seeding and retries idempotent.
    async fn upsert_upstream_key(&self, key: &StoredUpstreamKey) -> Result<(), StorageError>;
    /// Sets operator-controlled key enablement.
    ///
    /// `now_unix` is the mutation instant supplied by the calling service.
    /// When `enabled` is true it becomes the record's last-enablement
    /// instant; disable operations preserve the prior instant so recovery
    /// logic can compare failures against the last re-enable.
    async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
        now_unix: u64,
    ) -> Result<(), StorageError>;
}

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
