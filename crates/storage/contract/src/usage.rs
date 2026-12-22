//! Usage queries and the usage persistence port.

use std::future::Future;

use ocp_kernel_accounts::UserId;
use ocp_kernel_metering::UsageRecord;

use crate::error::StorageError;
use crate::usage_aggregate::UsageAggregate;
use crate::usage_rollup::UsageRollupDelta;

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
