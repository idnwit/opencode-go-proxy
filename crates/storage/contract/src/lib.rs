#![doc = include_str!("../README.md")]

use std::future::Future;

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Role, Team, TeamId, TeamMembership, TokenHash, UserId,
};
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;
use ocp_pipeline_core::ProtocolFamily;

mod alias;
mod keypool;
mod ops;
mod time;
mod timeseries;

pub use alias::{
    AliasAuditEntry, AliasChange, AliasDefinition, AliasStore, AliasTarget, MAX_ALIAS_TARGETS,
    StoredAlias,
};
pub use keypool::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
pub use ops::{OpsCheckpoint, OpsCheckpointStore};
pub use time::utc_day_key;
pub use timeseries::TimeSeriesStore;

/// Default upstream provider id used when a record or delta omits one.
pub const DEFAULT_PROVIDER: &str = "opencode-go";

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
    /// Group by downstream key id.
    DownstreamKey,
    /// Group by UTC day and exact model id (`YYYY-MM-DD|<model>`).
    DayModel,
    /// Group by upstream provider id.
    Provider,
    /// Group by exact model id and upstream provider (`<model>|<provider>`).
    ModelProvider,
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
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageAggregate {
    group: String,
    provider: String,
    requests: u64,
    incomplete_requests: u64,
    failed_requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    cost_micro_usd: u64,
    allowance: u64,
    first_byte_ms_sum: u64,
    first_byte_count: u64,
    total_ms_sum: u64,
    gen_ms_sum: u64,
    gen_output_tokens: u64,
    cost_known_requests: u64,
}

impl UsageAggregate {
    /// Creates one aggregate row with default provider and zeroed Phase 2 metrics.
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
            provider: DEFAULT_PROVIDER.to_owned(),
            requests,
            incomplete_requests: 0,
            failed_requests: 0,
            input_tokens,
            output_tokens,
            reasoning_tokens: 0,
            cache_read_tokens,
            cache_write_tokens: 0,
            cost_micro_usd,
            allowance,
            first_byte_ms_sum: 0,
            first_byte_count: 0,
            total_ms_sum: 0,
            gen_ms_sum: 0,
            gen_output_tokens: 0,
            cost_known_requests: 0,
        }
    }

    /// Sets the upstream provider id.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }
    /// Sets the incomplete request count.
    pub fn with_incomplete_requests(mut self, incomplete_requests: u64) -> Self {
        self.incomplete_requests = incomplete_requests;
        self
    }
    /// Sets the failed request count.
    pub fn with_failed_requests(mut self, failed_requests: u64) -> Self {
        self.failed_requests = failed_requests;
        self
    }
    /// Sets summed reasoning tokens.
    pub fn with_reasoning_tokens(mut self, reasoning_tokens: u64) -> Self {
        self.reasoning_tokens = reasoning_tokens;
        self
    }
    /// Sets summed cache-write tokens.
    pub fn with_cache_write_tokens(mut self, cache_write_tokens: u64) -> Self {
        self.cache_write_tokens = cache_write_tokens;
        self
    }
    /// Sets summed first-byte latency in milliseconds.
    pub fn with_first_byte_ms_sum(mut self, first_byte_ms_sum: u64) -> Self {
        self.first_byte_ms_sum = first_byte_ms_sum;
        self
    }
    /// Sets the count of requests with observed first-byte latency.
    pub fn with_first_byte_count(mut self, first_byte_count: u64) -> Self {
        self.first_byte_count = first_byte_count;
        self
    }
    /// Sets summed total latency in milliseconds.
    pub fn with_total_ms_sum(mut self, total_ms_sum: u64) -> Self {
        self.total_ms_sum = total_ms_sum;
        self
    }
    /// Sets summed generation duration in milliseconds.
    pub fn with_gen_ms_sum(mut self, gen_ms_sum: u64) -> Self {
        self.gen_ms_sum = gen_ms_sum;
        self
    }
    /// Sets summed output tokens for requests with generation duration.
    pub fn with_gen_output_tokens(mut self, gen_output_tokens: u64) -> Self {
        self.gen_output_tokens = gen_output_tokens;
        self
    }
    /// Sets the count of requests with known cost.
    pub fn with_cost_known_requests(mut self, cost_known_requests: u64) -> Self {
        self.cost_known_requests = cost_known_requests;
        self
    }

    /// Returns the group key.
    pub fn group(&self) -> &str {
        &self.group
    }
    /// Returns the upstream provider id.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns request count.
    pub fn requests(&self) -> u64 {
        self.requests
    }
    /// Returns incomplete request count.
    pub fn incomplete_requests(&self) -> u64 {
        self.incomplete_requests
    }
    /// Returns failed request count.
    pub fn failed_requests(&self) -> u64 {
        self.failed_requests
    }
    /// Returns summed input tokens.
    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }
    /// Returns summed output tokens.
    pub fn output_tokens(&self) -> u64 {
        self.output_tokens
    }
    /// Returns summed reasoning tokens.
    pub fn reasoning_tokens(&self) -> u64 {
        self.reasoning_tokens
    }
    /// Returns summed cache-read tokens.
    pub fn cache_read_tokens(&self) -> u64 {
        self.cache_read_tokens
    }
    /// Returns summed cache-write tokens.
    pub fn cache_write_tokens(&self) -> u64 {
        self.cache_write_tokens
    }
    /// Returns summed micro-USD cost.
    pub fn cost_micro_usd(&self) -> u64 {
        self.cost_micro_usd
    }
    /// Returns summed upstream allowance.
    pub fn allowance(&self) -> u64 {
        self.allowance
    }
    /// Returns summed first-byte latency in milliseconds.
    pub fn first_byte_ms_sum(&self) -> u64 {
        self.first_byte_ms_sum
    }
    /// Returns the count of requests with observed first-byte latency.
    pub fn first_byte_count(&self) -> u64 {
        self.first_byte_count
    }
    /// Returns summed total latency in milliseconds.
    pub fn total_ms_sum(&self) -> u64 {
        self.total_ms_sum
    }
    /// Returns summed generation duration in milliseconds.
    pub fn gen_ms_sum(&self) -> u64 {
        self.gen_ms_sum
    }
    /// Returns summed output tokens for requests with generation duration.
    pub fn gen_output_tokens(&self) -> u64 {
        self.gen_output_tokens
    }
    /// Returns the count of requests with known cost.
    pub fn cost_known_requests(&self) -> u64 {
        self.cost_known_requests
    }
}

/// One pre-aggregated usage rollup delta keyed by `(utc_day, user_id, downstream_key_id, provider, model, protocol)`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsageRollupDelta {
    utc_day: String,
    user_id: UserId,
    downstream_key_id: DownstreamKeyId,
    provider: String,
    model: Option<String>,
    protocol: ProtocolFamily,
    requests: u64,
    incomplete_requests: u64,
    failed_requests: u64,
    input_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
    cost_micro_usd: u64,
    allowance: u64,
    first_byte_ms_sum: u64,
    first_byte_count: u64,
    total_ms_sum: u64,
    gen_ms_sum: u64,
    gen_output_tokens: u64,
    cost_known_requests: u64,
}

impl UsageRollupDelta {
    /// Creates one usage rollup delta with default provider and zeroed Phase 2 metrics.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        utc_day: String,
        user_id: UserId,
        downstream_key_id: DownstreamKeyId,
        model: Option<String>,
        protocol: ProtocolFamily,
        requests: u64,
        input_tokens: u64,
        output_tokens: u64,
        reasoning_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
        cost_micro_usd: u64,
        allowance: u64,
    ) -> Self {
        Self {
            utc_day,
            user_id,
            downstream_key_id,
            provider: DEFAULT_PROVIDER.to_owned(),
            model,
            protocol,
            requests,
            incomplete_requests: 0,
            failed_requests: 0,
            input_tokens,
            output_tokens,
            reasoning_tokens,
            cache_read_tokens,
            cache_write_tokens,
            cost_micro_usd,
            allowance,
            first_byte_ms_sum: 0,
            first_byte_count: 0,
            total_ms_sum: 0,
            gen_ms_sum: 0,
            gen_output_tokens: 0,
            cost_known_requests: 0,
        }
    }

    /// Sets the upstream provider id.
    pub fn with_provider(mut self, provider: impl Into<String>) -> Self {
        self.provider = provider.into();
        self
    }
    /// Sets the incomplete request count.
    pub fn with_incomplete_requests(mut self, incomplete_requests: u64) -> Self {
        self.incomplete_requests = incomplete_requests;
        self
    }
    /// Sets the failed request count.
    pub fn with_failed_requests(mut self, failed_requests: u64) -> Self {
        self.failed_requests = failed_requests;
        self
    }
    /// Sets summed first-byte latency in milliseconds.
    pub fn with_first_byte_ms_sum(mut self, first_byte_ms_sum: u64) -> Self {
        self.first_byte_ms_sum = first_byte_ms_sum;
        self
    }
    /// Sets the count of requests with observed first-byte latency.
    pub fn with_first_byte_count(mut self, first_byte_count: u64) -> Self {
        self.first_byte_count = first_byte_count;
        self
    }
    /// Sets summed total latency in milliseconds.
    pub fn with_total_ms_sum(mut self, total_ms_sum: u64) -> Self {
        self.total_ms_sum = total_ms_sum;
        self
    }
    /// Sets summed generation duration in milliseconds.
    pub fn with_gen_ms_sum(mut self, gen_ms_sum: u64) -> Self {
        self.gen_ms_sum = gen_ms_sum;
        self
    }
    /// Sets summed output tokens for requests with generation duration.
    pub fn with_gen_output_tokens(mut self, gen_output_tokens: u64) -> Self {
        self.gen_output_tokens = gen_output_tokens;
        self
    }
    /// Sets the count of requests with known cost.
    pub fn with_cost_known_requests(mut self, cost_known_requests: u64) -> Self {
        self.cost_known_requests = cost_known_requests;
        self
    }

    /// Returns the UTC calendar date formatted as `YYYY-MM-DD`.
    pub fn utc_day(&self) -> &str {
        &self.utc_day
    }
    /// Returns the internal member id.
    pub fn user_id(&self) -> &UserId {
        &self.user_id
    }
    /// Returns the downstream key id.
    pub fn downstream_key_id(&self) -> &DownstreamKeyId {
        &self.downstream_key_id
    }
    /// Returns the upstream provider id.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns the exact model id when present.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }
    /// Returns the endpoint protocol family.
    pub fn protocol(&self) -> ProtocolFamily {
        self.protocol
    }
    /// Returns completed + incomplete request count.
    pub fn requests(&self) -> u64 {
        self.requests
    }
    /// Returns incomplete request count.
    pub fn incomplete_requests(&self) -> u64 {
        self.incomplete_requests
    }
    /// Returns failed request count.
    pub fn failed_requests(&self) -> u64 {
        self.failed_requests
    }
    /// Returns summed input tokens.
    pub fn input_tokens(&self) -> u64 {
        self.input_tokens
    }
    /// Returns summed output tokens.
    pub fn output_tokens(&self) -> u64 {
        self.output_tokens
    }
    /// Returns summed reasoning tokens.
    pub fn reasoning_tokens(&self) -> u64 {
        self.reasoning_tokens
    }
    /// Returns summed cache-read tokens.
    pub fn cache_read_tokens(&self) -> u64 {
        self.cache_read_tokens
    }
    /// Returns summed cache-write tokens.
    pub fn cache_write_tokens(&self) -> u64 {
        self.cache_write_tokens
    }
    /// Returns summed micro-USD cost.
    pub fn cost_micro_usd(&self) -> u64 {
        self.cost_micro_usd
    }
    /// Returns summed upstream allowance.
    pub fn allowance(&self) -> u64 {
        self.allowance
    }
    /// Returns summed first-byte latency in milliseconds.
    pub fn first_byte_ms_sum(&self) -> u64 {
        self.first_byte_ms_sum
    }
    /// Returns the count of requests with observed first-byte latency.
    pub fn first_byte_count(&self) -> u64 {
        self.first_byte_count
    }
    /// Returns summed total latency in milliseconds.
    pub fn total_ms_sum(&self) -> u64 {
        self.total_ms_sum
    }
    /// Returns summed generation duration in milliseconds.
    pub fn gen_ms_sum(&self) -> u64 {
        self.gen_ms_sum
    }
    /// Returns summed output tokens for requests with generation duration.
    pub fn gen_output_tokens(&self) -> u64 {
        self.gen_output_tokens
    }
    /// Returns the count of requests with known cost.
    pub fn cost_known_requests(&self) -> u64 {
        self.cost_known_requests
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
    /// Sets the console role for one member.
    ///
    /// The absent member fails with [`StorageError::NotFound`]. Role guard
    /// rules (self-demotion, last active admin) belong to the use-case layer.
    fn set_member_role(
        &self,
        id: &UserId,
        role: Role,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether one member is enabled for console and inference.
    ///
    /// The absent member fails with [`StorageError::NotFound`]. Enablement
    /// guard rules belong to the use-case layer.
    fn set_member_enabled(
        &self,
        id: &UserId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether request/response tracing is enabled for one member.
    ///
    /// The absent member fails with [`StorageError::NotFound`].
    fn set_member_trace_enabled(
        &self,
        id: &UserId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether request/response tracing is enabled for one token.
    ///
    /// The absent token fails with [`StorageError::NotFound`].
    fn set_token_trace_enabled(
        &self,
        id: &DownstreamKeyId,
        enabled: bool,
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
    /// Idempotently applies a batch of pre-aggregated usage rollup deltas.
    ///
    /// Returns `Ok(true)` if `batch_id` was newly applied, or `Ok(false)` if
    /// `batch_id` was already applied.
    fn upsert_usage_rollups(
        &self,
        batch_id: &str,
        deltas: &[UsageRollupDelta],
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;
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
