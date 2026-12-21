# Storage contract

Hexagonal storage ports for accounts, usage, quota, upstream keys, and model aliases.

## Quick start

Implement the narrow store traits for a persistence backend. The in-memory and SQLite adapters provide production references.

## Mock implementation

A canned stub store implementing every storage port: reads return empty results, writes succeed and drop the data. Simpler than the in-memory adapter; useful when a consumer only needs the ports to exist.

```rust
use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Role, Team, TeamId, TeamMembership, TokenHash, UserId,
};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{
    AccountStore, AliasAuditEntry, AliasChange, AliasStore, KeyPoolStore, QuotaStore,
    StorageError, StoredAlias, StoredUpstreamKey, UsageAggregate, UsageQuery, UsageRollupDelta,
    UsageStore,
};

/// A fixed-value store: every read is empty, every write is a no-op success.
pub struct StubStore;

impl AccountStore for StubStore {
    async fn find_token(
        &self,
        _hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
        Ok(None)
    }
    async fn find_member(&self, _id: &UserId) -> Result<Option<Member>, StorageError> {
        Ok(None)
    }
    async fn list_members(&self) -> Result<Vec<Member>, StorageError> {
        Ok(vec![])
    }
    async fn upsert_member(&self, _member: &Member) -> Result<(), StorageError> {
        Ok(())
    }
    async fn create_token(&self, _token: &DownstreamToken) -> Result<(), StorageError> {
        Ok(())
    }
    async fn revoke_token(&self, _id: &DownstreamKeyId) -> Result<(), StorageError> {
        Ok(())
    }
    async fn replace_token(
        &self,
        _old_id: &DownstreamKeyId,
        _new_token: &DownstreamToken,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn list_tokens(&self, _owner: &UserId) -> Result<Vec<DownstreamToken>, StorageError> {
        Ok(vec![])
    }
    async fn touch_token(&self, _id: &DownstreamKeyId, _used_at_unix: u64) -> Result<(), StorageError> {
        Ok(())
    }
    async fn set_member_trace_enabled(&self, _id: &UserId, _enabled: bool) -> Result<(), StorageError> {
        Ok(())
    }
    async fn set_member_role(&self, _id: &UserId, _role: Role) -> Result<(), StorageError> {
        Ok(())
    }
    async fn set_member_enabled(&self, _id: &UserId, _enabled: bool) -> Result<(), StorageError> {
        Ok(())
    }
    async fn set_token_trace_enabled(
        &self,
        _id: &DownstreamKeyId,
        _enabled: bool,
    ) -> Result<(), StorageError> {
        Ok(())
    }
}

impl UsageStore for StubStore {
    async fn append_usage(&self, _record: UsageRecord) -> Result<(), StorageError> {
        Ok(())
    }
    async fn query_usage(&self, _query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        Ok(vec![])
    }
    async fn member_usage(
        &self,
        _user: &UserId,
        _limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        Ok(vec![])
    }
    async fn upsert_usage_rollups(
        &self,
        _batch_id: &str,
        _deltas: &[UsageRollupDelta],
    ) -> Result<bool, StorageError> {
        Ok(true)
    }
}

impl QuotaStore for StubStore {
    async fn private_policy(&self, _user: &UserId) -> Result<Option<QuotaPolicy>, StorageError> {
        Ok(None)
    }
    async fn set_private_policy(
        &self,
        _user: &UserId,
        _policy: Option<QuotaPolicy>,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn team_policies_for_member(
        &self,
        _user: &UserId,
    ) -> Result<Vec<QuotaPolicy>, StorageError> {
        Ok(vec![])
    }
    async fn upsert_team(&self, _team: &Team) -> Result<(), StorageError> {
        Ok(())
    }
    async fn find_team(&self, _id: &TeamId) -> Result<Option<Team>, StorageError> {
        Ok(None)
    }
    async fn list_teams(&self) -> Result<Vec<Team>, StorageError> {
        Ok(vec![])
    }
    async fn delete_team(&self, _id: &TeamId) -> Result<(), StorageError> {
        Ok(())
    }
    async fn upsert_membership(&self, _membership: &TeamMembership) -> Result<(), StorageError> {
        Ok(())
    }
    async fn remove_membership(&self, _team: &TeamId, _user: &UserId) -> Result<(), StorageError> {
        Ok(())
    }
    async fn memberships_for_member(
        &self,
        _user: &UserId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        Ok(vec![])
    }
    async fn memberships_for_team(
        &self,
        _team: &TeamId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        Ok(vec![])
    }
}

impl KeyPoolStore for StubStore {
    async fn list_upstream_keys(&self) -> Result<Vec<StoredUpstreamKey>, StorageError> {
        Ok(vec![])
    }
    async fn upsert_upstream_key(&self, _key: &StoredUpstreamKey) -> Result<(), StorageError> {
        Ok(())
    }
    async fn upsert_upstream_keys(
        &self,
        _keys: &[StoredUpstreamKey],
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn set_upstream_key_enabled(
        &self,
        _id: &KeyId,
        _enabled: bool,
        _now_unix: u64,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn set_upstream_key_free_models_enabled(
        &self,
        _id: &KeyId,
        _enabled: bool,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn set_upstream_key_trace_enabled(
        &self,
        _id: &KeyId,
        _enabled: bool,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn latch_invalid_credential(
        &self,
        _id: &KeyId,
        _observed_at_unix: u64,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn delete_upstream_key(&self, _id: &KeyId) -> Result<(), StorageError> {
        Ok(())
    }
}

impl AliasStore for StubStore {
    async fn list_aliases(&self) -> Result<Vec<StoredAlias>, StorageError> {
        Ok(vec![])
    }
    async fn find_alias(&self, _id: &str) -> Result<Option<StoredAlias>, StorageError> {
        Ok(None)
    }
    async fn apply_alias_change(
        &self,
        _change: AliasChange,
        _audit: AliasAuditEntry,
    ) -> Result<(), StorageError> {
        Ok(())
    }
    async fn list_alias_audit(&self, _id: &str) -> Result<Vec<AliasAuditEntry>, StorageError> {
        Ok(vec![])
    }
}
```

## Tested behaviors

- The mock implementation above compiles against every port method as a
  doctest, proving the trait surface stays implementable with no state.
- Behavioral port coverage lives in the in-memory adapter's contract tests,
  including member and team reads and both membership listing directions.
- enablement writes carry the enablement timestamp used by cross-service invalid-credential recovery ordering.
- disable-cause records persist through upserts; operator disable records manual cause, enable clears it, and invalid-credential latch preserves the last-enablement instant.
- invalid-credential latches are conditional and atomic: stale observations no-op, manual disables stay manual, and missing keys return not found.
- batch upstream-key upserts validate uniqueness against original state and apply atomically; conflicts mutate nothing.
- team-name uniqueness is enforced atomically by upserts in every adapter; collisions conflict without mutation.
- team deletion removes the team and its memberships atomically, returns not found for unknown ids, and leaves other teams’ memberships untouched.
- usage dedupe enforces unique ids; bounded in-memory retention can lose dedupe for evicted ids (`TBD: bounded dedupe horizon`).
- Alias ids, target bounds, uniqueness, and weights are validated by the contract constructors; a stored alias may be an empty draft while the servable definition always carries 1..16 targets with at least one positive weight.
- Alias changes apply together with their audit entry: create is insert-only (an existing id conflicts), updates and deletes compare the stored version, and a rejected change leaves both the row and the audit trail untouched.
