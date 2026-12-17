#![doc = include_str!("../README.md")]

use std::future::Future;

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Team, TeamId, TeamMembership, TokenHash, UserId,
};
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;

mod keypool;

pub use keypool::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};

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
    ///
    /// Bounds above `i64::MAX` are rejected as unreachable: the durable
    /// SQLite adapter binds timestamps as signed 64-bit integers, so accepting
    /// them would make adapters disagree.
    pub fn new(
        user_id: Option<UserId>,
        from_unix_ms: u64,
        to_unix_ms: u64,
        group: UsageGroup,
    ) -> Result<Self, StorageError> {
        if from_unix_ms >= to_unix_ms
            || from_unix_ms > i64::MAX as u64
            || to_unix_ms > i64::MAX as u64
        {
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
pub trait AccountStore {
    /// Finds the enabled member and token metadata for one token hash.
    fn find_token(
        &self,
        hash: &TokenHash,
    ) -> impl Future<Output = Result<Option<(Member, DownstreamToken)>, StorageError>> + Send;
    /// Reads one member by id, including disabled members.
    fn find_member(
        &self,
        id: &UserId,
    ) -> impl Future<Output = Result<Option<Member>, StorageError>> + Send;
    /// Lists all members in deterministic id order.
    fn list_members(&self) -> impl Future<Output = Result<Vec<Member>, StorageError>> + Send;
    /// Creates or updates a member provisioned from console identity.
    ///
    /// Private quota policies have exactly one source of truth: the
    /// [`QuotaStore`] port. When the upserted member carries a private policy
    /// it syncs into that store as if set through it; a member carrying no
    /// policy leaves any existing policy unchanged, because provisioning
    /// upserts are unconditional and must never clear operator-set policies.
    /// Member reads always reflect the policy store, so the two views can
    /// never disagree.
    fn upsert_member(
        &self,
        member: &Member,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Stores newly created token metadata.
    fn create_token(
        &self,
        token: &DownstreamToken,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Revokes one token immediately for new requests.
    fn revoke_token(
        &self,
        id: &DownstreamKeyId,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Atomically revokes `old_id` and stores `new_token`.
    ///
    /// Fails with [`StorageError::NotFound`] if `old_id` does not exist, or
    /// [`StorageError::Conflict`] if `old_id` is already revoked or
    /// `new_token` collides on id or hash (leaving `old_id` active).
    fn replace_token(
        &self,
        old_id: &DownstreamKeyId,
        new_token: &DownstreamToken,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Lists one member's token metadata.
    fn list_tokens(
        &self,
        owner: &UserId,
    ) -> impl Future<Output = Result<Vec<DownstreamToken>, StorageError>> + Send;
    /// Marks a token as used without storing key material.
    fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// Append-only usage persistence port.
pub trait UsageStore {
    /// Appends one immutable usage record.
    ///
    /// Record ids are unique: appending an already-stored record id returns
    /// [`StorageError::Conflict`] and stores nothing. This makes retried
    /// delivery idempotent across restarts and concurrent appends. Bounded
    /// in-memory retention may evict ids; `TBD:` bounded dedupe horizon.
    fn append_usage(
        &self,
        record: UsageRecord,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Reads aggregate rows for a bounded query.
    fn query_usage(
        &self,
        query: &UsageQuery,
    ) -> impl Future<Output = Result<Vec<UsageAggregate>, StorageError>> + Send;
    /// Reads one member's newest individual records, bounded by `limit`.
    fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<UsageRecord>, StorageError>> + Send;
}

/// Quota-policy and team persistence port.
pub trait QuotaStore {
    /// Reads one member's private policy. This port is the single source of
    /// truth for private policies; copies carried on member aggregates are
    /// write-time sync input only.
    fn private_policy(
        &self,
        user: &UserId,
    ) -> impl Future<Output = Result<Option<QuotaPolicy>, StorageError>> + Send;
    /// Replaces one member's private policy.
    fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Reads the policies of every team one member belongs to.
    fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> impl Future<Output = Result<Vec<QuotaPolicy>, StorageError>> + Send;
    /// Creates or replaces a team and its allocation policy.
    ///
    /// Team names are unique: an upsert whose name is held by another team
    /// fails with [`StorageError::Conflict`], atomically with no mutation.
    /// Re-upserting a team while keeping its own name succeeds.
    fn upsert_team(&self, team: &Team) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Reads one team by id.
    fn find_team(
        &self,
        id: &TeamId,
    ) -> impl Future<Output = Result<Option<Team>, StorageError>> + Send;
    /// Lists all teams in deterministic id order.
    fn list_teams(&self) -> impl Future<Output = Result<Vec<Team>, StorageError>> + Send;
    /// Deletes one team and cascades every membership in it.
    ///
    /// Deleting an absent team returns [`StorageError::NotFound`]. The team
    /// row and its memberships are removed atomically.
    fn delete_team(&self, id: &TeamId) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Creates or replaces bare team membership.
    fn upsert_membership(
        &self,
        membership: &TeamMembership,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Removes one bare membership.
    fn remove_membership(
        &self,
        team: &TeamId,
        user: &UserId,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Lists one member's team memberships in deterministic team-id order.
    fn memberships_for_member(
        &self,
        user: &UserId,
    ) -> impl Future<Output = Result<Vec<TeamMembership>, StorageError>> + Send;
    /// Lists one team's memberships in deterministic member-id order.
    fn memberships_for_team(
        &self,
        team: &TeamId,
    ) -> impl Future<Output = Result<Vec<TeamMembership>, StorageError>> + Send;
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
