//! `P1` isolation: a failed last-used metadata write never rejects inference,
//! while authentication and quota reads stay fail-closed.

use ocp_internal_api::{QuotaVerdict, ValidateRequest, ValidateResponse};
use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, Role, Team, TeamId, TeamMembership, TokenHash, UserId,
};
use ocp_kernel_metering::UsageRecord;
use ocp_kernel_quota::{Dimension, QuotaPolicy};
use ocp_storage_contract::{
    AccountStore, QuotaStore, StorageError, UsageAggregate, UsageQuery, UsageRollupDelta,
    UsageStore,
};
use ocp_storage_inmem::InMemoryStorage;

use super::tests::{NOW, finite_policy, seed_member_with_token};
use super::validate;

/// The one storage call that fails; everything else delegates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Fault {
    Touch,
    FindToken,
    PrivatePolicy,
    TeamPolicies,
    Usage,
}

struct FaultyStore {
    inner: InMemoryStorage,
    fault: Fault,
}

impl FaultyStore {
    fn check(&self, call: Fault) -> Result<(), StorageError> {
        if self.fault == call {
            return Err(StorageError::Unavailable);
        }
        Ok(())
    }
}

const UNUSED: &str = "validate never calls this port method";

impl AccountStore for FaultyStore {
    async fn find_token(
        &self,
        hash: &TokenHash,
    ) -> Result<Option<(Member, DownstreamToken)>, StorageError> {
        self.check(Fault::FindToken)?;
        self.inner.find_token(hash).await
    }
    async fn touch_token(&self, id: &DownstreamKeyId, at: u64) -> Result<(), StorageError> {
        self.check(Fault::Touch)?;
        self.inner.touch_token(id, at).await
    }
    async fn find_member(&self, _: &UserId) -> Result<Option<Member>, StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn list_members(&self) -> Result<Vec<Member>, StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn upsert_member(&self, _: &Member) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn create_token(&self, _: &DownstreamToken) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn revoke_token(&self, _: &DownstreamKeyId) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn replace_token(
        &self,
        _: &DownstreamKeyId,
        _: &DownstreamToken,
    ) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn list_tokens(&self, _: &UserId) -> Result<Vec<DownstreamToken>, StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn set_member_role(&self, _: &UserId, _: Role) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn set_member_enabled(&self, _: &UserId, _: bool) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn set_member_trace_enabled(&self, _: &UserId, _: bool) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn set_token_trace_enabled(
        &self,
        _: &DownstreamKeyId,
        _: bool,
    ) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
}

impl QuotaStore for FaultyStore {
    async fn private_policy(&self, user: &UserId) -> Result<Option<QuotaPolicy>, StorageError> {
        self.check(Fault::PrivatePolicy)?;
        self.inner.private_policy(user).await
    }
    async fn team_policies_for_member(
        &self,
        user: &UserId,
    ) -> Result<Vec<QuotaPolicy>, StorageError> {
        self.check(Fault::TeamPolicies)?;
        self.inner.team_policies_for_member(user).await
    }
    async fn set_private_policy(
        &self,
        _: &UserId,
        _: Option<QuotaPolicy>,
    ) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn upsert_team(&self, _: &Team) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn find_team(&self, _: &TeamId) -> Result<Option<Team>, StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn list_teams(&self) -> Result<Vec<Team>, StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn delete_team(&self, _: &TeamId) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn upsert_membership(&self, _: &TeamMembership) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn remove_membership(&self, _: &TeamId, _: &UserId) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn memberships_for_member(
        &self,
        _: &UserId,
    ) -> Result<Vec<TeamMembership>, StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn memberships_for_team(&self, _: &TeamId) -> Result<Vec<TeamMembership>, StorageError> {
        unreachable!("{UNUSED}")
    }
}

impl UsageStore for FaultyStore {
    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        self.check(Fault::Usage)?;
        self.inner.query_usage(query).await
    }
    async fn append_usage(&self, _: UsageRecord) -> Result<(), StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn member_usage(&self, _: &UserId, _: usize) -> Result<Vec<UsageRecord>, StorageError> {
        unreachable!("{UNUSED}")
    }
    async fn upsert_usage_rollups(
        &self,
        _: &str,
        _: &[UsageRollupDelta],
    ) -> Result<bool, StorageError> {
        unreachable!("{UNUSED}")
    }
}

async fn validate_with(fault: Fault) -> Result<ValidateResponse, crate::error::AccountError> {
    let inner = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&inner, 1).await;
    let policy = finite_policy(Dimension::CostTotal, 1_000);
    inner.set_private_policy(&user, Some(policy)).await.unwrap();
    let store = FaultyStore { inner, fault };
    validate(&store, &ValidateRequest::new(hash, "muse-large"), NOW).await
}

#[tokio::test]
async fn failed_last_used_write_never_rejects_inference() {
    let Ok(ValidateResponse::Known { enabled, quota, .. }) = validate_with(Fault::Touch).await
    else {
        panic!("case=touch-failure must still validate");
    };
    assert!(enabled, "case=enabled");
    assert_eq!(quota, QuotaVerdict::Allow, "case=quota-still-evaluated");
}

#[tokio::test]
async fn authentication_and_quota_reads_stay_fail_closed() {
    for fault in [
        Fault::FindToken,
        Fault::PrivatePolicy,
        Fault::TeamPolicies,
        Fault::Usage,
    ] {
        assert!(validate_with(fault).await.is_err(), "case={fault:?}");
    }
}
