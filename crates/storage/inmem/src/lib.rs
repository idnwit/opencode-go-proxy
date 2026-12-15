#![doc = include_str!("../README.md")]

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Team, TeamId, TeamMembership, TokenHash, UserId,
};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{
    AccountStore, KeyPoolStore, QuotaStore, StorageError, StoredUpstreamKey, UsageAggregate,
    UsageQuery, UsageStore,
};

/// In-memory storage adapter whose owner and bounded message runtime are implementation details.
pub struct InMemoryStorage {
    started: bool,
}

impl InMemoryStorage {
    /// Creates an empty in-memory storage owner shell.
    pub fn new() -> Self {
        Self { started: false }
    }

    /// Returns whether the storage owner has been started.
    pub fn started(&self) -> bool {
        self.started
    }
}

impl Default for InMemoryStorage {
    fn default() -> Self {
        Self::new()
    }
}

impl AccountStore for InMemoryStorage {
    async fn find_token(
        &self,
        hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
        let _ = hash;
        todo!()
    }

    async fn upsert_member(&self, member: &Member) -> Result<(), StorageError> {
        let _ = member;
        todo!()
    }

    async fn create_token(&self, token: &DownstreamToken) -> Result<(), StorageError> {
        let _ = token;
        todo!()
    }

    async fn revoke_token(&self, id: &DownstreamKeyId) -> Result<(), StorageError> {
        let _ = id;
        todo!()
    }

    async fn list_tokens(&self, owner: &UserId) -> Result<Vec<DownstreamToken>, StorageError> {
        let _ = owner;
        todo!()
    }

    async fn touch_token(
        &self,
        id: &DownstreamKeyId,
        used_at_unix: u64,
    ) -> Result<(), StorageError> {
        let _ = (id, used_at_unix);
        todo!()
    }
}

impl UsageStore for InMemoryStorage {
    async fn append_usage(&self, record: UsageRecord) -> Result<(), StorageError> {
        let _ = record;
        todo!()
    }

    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        let _ = query;
        todo!()
    }

    async fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        let _ = (user, limit);
        todo!()
    }
}

impl QuotaStore for InMemoryStorage {
    async fn private_policy(&self, user: &UserId) -> Result<Option<QuotaPolicy>, StorageError> {
        let _ = user;
        todo!()
    }

    async fn set_private_policy(
        &self,
        user: &UserId,
        policy: Option<QuotaPolicy>,
    ) -> Result<(), StorageError> {
        let _ = (user, policy);
        todo!()
    }

    async fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<QuotaPolicy>, StorageError> {
        let _ = user;
        todo!()
    }

    async fn upsert_team(&self, team: &Team) -> Result<(), StorageError> {
        let _ = team;
        todo!()
    }

    async fn upsert_membership(&self, membership: &TeamMembership) -> Result<(), StorageError> {
        let _ = membership;
        todo!()
    }

    async fn remove_membership(&self, team: &TeamId, user: &UserId) -> Result<(), StorageError> {
        let _ = (team, user);
        todo!()
    }
}

impl KeyPoolStore for InMemoryStorage {
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError> {
        todo!()
    }

    async fn upsert_upstream_key(&self, key: &StoredUpstreamKey) -> Result<(), StorageError> {
        let _ = key;
        todo!()
    }

    async fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> Result<(), StorageError> {
        let _ = (id, enabled);
        todo!()
    }
}
