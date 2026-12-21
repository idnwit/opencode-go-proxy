//! Cloneable storage handle used only by the composition root.
//!
//! `InMemoryStorage` correctly exposes no clone semantics: cloning a persistence
//! adapter is not generally meaningful. Composition needs several feature
//! services to share this one v1 adapter, so this local handle makes the
//! sharing explicit while keeping all mutation behind the same port methods.

use std::sync::Arc;

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Team, TeamId, TeamMembership, TokenHash, UserId,
};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;
use ocp_metrics_engine::{CompactionReport, IngestPoint, RangeQuery, TimeSeriesStream};
use ocp_storage_contract::{
    AccountStore, AliasAuditEntry, AliasChange, AliasStore, KeyPoolStore, OpsCheckpoint,
    OpsCheckpointStore, QuotaStore, StorageError, StoredAlias, StoredUpstreamKey, TimeSeriesStore,
    UsageAggregate, UsageQuery, UsageRollupDelta, UsageStore,
};
use ocp_storage_inmem::InMemoryStorage;

/// Cloneable handle to the single in-memory storage owner selected for v1.
#[derive(Clone)]
pub struct SharedStorage {
    inner: Arc<InMemoryStorage>,
}

impl SharedStorage {
    /// Creates a handle around a new empty in-memory adapter.
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(InMemoryStorage::new()),
        }
    }
}

impl AccountStore for SharedStorage {
    async fn find_token(
        &self,
        hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
        self.inner.find_token(hash).await
    }

    async fn find_member(&self, id: &UserId) -> Result<Option<Member>, StorageError> {
        self.inner.find_member(id).await
    }

    async fn list_members(&self) -> Result<Vec<Member>, StorageError> {
        self.inner.list_members().await
    }

    async fn upsert_member(&self, member: &Member) -> Result<(), StorageError> {
        self.inner.upsert_member(member).await
    }

    async fn create_token(&self, token: &DownstreamToken) -> Result<(), StorageError> {
        self.inner.create_token(token).await
    }

    async fn revoke_token(&self, id: &DownstreamKeyId) -> Result<(), StorageError> {
        self.inner.revoke_token(id).await
    }

    async fn replace_token(
        &self,
        old_id: &DownstreamKeyId,
        new_token: &DownstreamToken,
    ) -> Result<(), StorageError> {
        self.inner.replace_token(old_id, new_token).await
    }

    async fn list_tokens(&self, owner: &UserId) -> Result<Vec<DownstreamToken>, StorageError> {
        self.inner.list_tokens(owner).await
    }

    async fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> Result<(), StorageError> {
        self.inner.touch_token(id, used_at_unix).await
    }

    async fn set_member_role(
        &self,
        id: &UserId,
        role: ocp_kernel_accounts::Role,
    ) -> Result<(), StorageError> {
        self.inner.set_member_role(id, role).await
    }

    async fn set_member_enabled(&self, id: &UserId, enabled: bool) -> Result<(), StorageError> {
        self.inner.set_member_enabled(id, enabled).await
    }

    async fn set_member_trace_enabled(
        &self,
        id: &UserId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.inner.set_member_trace_enabled(id, enabled).await
    }

    async fn set_token_trace_enabled(
        &self,
        id: &DownstreamKeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.inner.set_token_trace_enabled(id, enabled).await
    }
}

impl UsageStore for SharedStorage {
    async fn append_usage(&self, record: UsageRecord) -> Result<(), StorageError> {
        self.inner.append_usage(record).await
    }

    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        self.inner.query_usage(query).await
    }

    async fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        self.inner.member_usage(user, limit).await
    }

    async fn upsert_usage_rollups(
        &self,
        batch_id: &str,
        deltas: &[UsageRollupDelta],
    ) -> Result<bool, StorageError> {
        self.inner.upsert_usage_rollups(batch_id, deltas).await
    }
}

impl QuotaStore for SharedStorage {
    async fn private_policy(&self, user: &UserId) -> Result<Option<QuotaPolicy>, StorageError> {
        self.inner.private_policy(user).await
    }

    async fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), StorageError> {
        self.inner.set_private_policy(user, policy).await
    }

    async fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<QuotaPolicy>, StorageError> {
        self.inner.team_policies_for_member(user).await
    }

    async fn upsert_team(&self, team: &Team) -> Result<(), StorageError> {
        self.inner.upsert_team(team).await
    }

    async fn find_team(&self, id: &TeamId) -> Result<Option<Team>, StorageError> {
        self.inner.find_team(id).await
    }

    async fn list_teams(&self) -> Result<Vec<Team>, StorageError> {
        self.inner.list_teams().await
    }

    async fn delete_team(&self, id: &TeamId) -> Result<(), StorageError> {
        self.inner.delete_team(id).await
    }

    async fn upsert_membership(&self, membership: &TeamMembership) -> Result<(), StorageError> {
        self.inner.upsert_membership(membership).await
    }

    async fn remove_membership(&self, team: &TeamId, user: &UserId) -> Result<(), StorageError> {
        self.inner.remove_membership(team, user).await
    }

    async fn memberships_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        self.inner.memberships_for_member(user).await
    }

    async fn memberships_for_team(
        &self,
        team: &TeamId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        self.inner.memberships_for_team(team).await
    }
}

impl KeyPoolStore for SharedStorage {
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError> {
        self.inner.list_upstream_keys().await
    }

    async fn upsert_upstream_key(&self, key: &StoredUpstreamKey) -> Result<(), StorageError> {
        self.inner.upsert_upstream_key(key).await
    }

    async fn upsert_upstream_keys(&self, keys: &[StoredUpstreamKey]) -> Result<(), StorageError> {
        self.inner.upsert_upstream_keys(keys).await
    }

    async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
        now_unix: u64,
    ) -> Result<(), StorageError> {
        self.inner
            .set_upstream_key_enabled(id, enabled, now_unix)
            .await
    }

    async fn set_upstream_key_free_models_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.inner
            .set_upstream_key_free_models_enabled(id, enabled)
            .await
    }

    async fn set_upstream_key_trace_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        self.inner.set_upstream_key_trace_enabled(id, enabled).await
    }

    async fn latch_invalid_credential(
        &self,
        id: &KeyId,
        observed_at_unix: u64,
    ) -> Result<(), StorageError> {
        self.inner
            .latch_invalid_credential(id, observed_at_unix)
            .await
    }

    async fn delete_upstream_key(&self, id: &KeyId) -> Result<(), StorageError> {
        self.inner.delete_upstream_key(id).await
    }
}

impl OpsCheckpointStore for SharedStorage {
    async fn load_ops_checkpoints(&self) -> Result<Vec<OpsCheckpoint>, StorageError> {
        self.inner.load_ops_checkpoints().await
    }

    async fn ingest_ops_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
        checkpoints: &[OpsCheckpoint],
    ) -> Result<bool, StorageError> {
        self.inner
            .ingest_ops_batch(batch_id, now_unix_s, points, checkpoints)
            .await
    }
}

impl AliasStore for SharedStorage {
    async fn list_aliases(&self) -> Result<Vec<StoredAlias>, StorageError> {
        self.inner.list_aliases().await
    }

    async fn find_alias(&self, id: &str) -> Result<Option<StoredAlias>, StorageError> {
        self.inner.find_alias(id).await
    }

    async fn apply_alias_change(
        &self,
        change: AliasChange,
        audit: AliasAuditEntry,
    ) -> Result<(), StorageError> {
        self.inner.apply_alias_change(change, audit).await
    }

    async fn list_alias_audit(&self, id: &str) -> Result<Vec<AliasAuditEntry>, StorageError> {
        self.inner.list_alias_audit(id).await
    }
}

impl TimeSeriesStore for SharedStorage {
    async fn ingest_batch(
        &self,
        batch_id: &str,
        now_unix_s: u64,
        points: &[IngestPoint],
    ) -> Result<bool, StorageError> {
        self.inner.ingest_batch(batch_id, now_unix_s, points).await
    }

    async fn query_range(&self, query: &RangeQuery) -> Result<Vec<TimeSeriesStream>, StorageError> {
        self.inner.query_range(query).await
    }

    async fn compact_and_prune(
        &self,
        now_unix_s: u64,
        batch_ttl_s: u64,
    ) -> Result<CompactionReport, StorageError> {
        self.inner.compact_and_prune(now_unix_s, batch_ttl_s).await
    }
}
