//! Admin flow tests: tokens, history pagination, admin fleet, team editing over the in-memory storage adapter.
//!
//! Composition correctness is cross-checked against the kernel `virtual_quota`
//! oracle rather than restating the formula (`verification.md` rule 5).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ocp_kernel_accounts::{DownstreamKeyId, Member, Role, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_pipeline_core::{ProtocolFamily, UsageObservation};
use ocp_storage_contract::{AccountStore, UsageStore};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

use crate::{ClockSource, ConsoleError, ConsoleIdentity, ConsoleUseCases, RandomnessSource};

/// Fixed test time: 2024-02-15T12:00:00Z.
const NOW: u64 = 1_708_099_200;

struct NoopExchange;

impl UpstreamExchange for NoopExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        Ok(None)
    }
    async fn cancel(self) -> Result<(), UpstreamError> {
        Ok(())
    }
}

struct NoopUpstream;

impl UpstreamClient for NoopUpstream {
    type Exchange = NoopExchange;
    async fn open_exchange(
        &self,
        _request: UpstreamRequest,
        _credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        Err(UpstreamError::Unreachable)
    }
    async fn model_catalog(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        Ok(ModelCatalog::from_bytes(b"{}".to_vec()))
    }
    async fn usage(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<UpstreamUsage, UpstreamError> {
        Ok(UpstreamUsage::new(None, None, None))
    }
}

fn harness() -> ConsoleUseCases<InMemoryStorage, NoopUpstream> {
    let bytes = Arc::new(Mutex::new(0u8));
    let randomness: RandomnessSource = Box::new(move || {
        let mut guard = bytes.lock().expect("test lock");
        *guard = guard.wrapping_add(1);
        // xorshift64 stream seeded by the call counter: distinct plaintexts
        // per call across the small test range, verified by construction.
        let mut state = u64::from(*guard) | 1;
        std::array::from_fn(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % 256) as u8
        })
    });
    let clock: ClockSource = Box::new(|| NOW);
    ConsoleUseCases::new(
        InMemoryStorage::new(),
        NoopUpstream,
        randomness,
        clock,
        Box::new(crate::NullPoolRuntime),
    )
}

/// Writes a minimal provisioned member record for membership-dependent tests.
async fn provision<S>(storage: &S, user: &str)
where
    S: AccountStore,
{
    let member = ocp_kernel_accounts::Member::new(
        UserId::new(user),
        format!("sub-{user}"),
        format!("{user}@example.com"),
        user.to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    storage.upsert_member(&member).await.expect("upsert member");
}

fn member_identity() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "sess-1".to_owned())
}

fn admin_identity() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("admin-1"), Role::Admin, "sess-2".to_owned())
}

#[allow(
    clippy::too_many_arguments,
    reason = "test fixture builder mirrors the record schema"
)]
fn usage_record(
    id: &str,
    user: &str,
    key: &str,
    model: &str,
    ts_ms: u64,
    input: u64,
    output: u64,
    cost: u64,
) -> UsageRecord {
    let observation = UsageObservation::new(
        ProtocolFamily::AnthropicMessages,
        Some(model.to_owned()),
        ocp_pipeline_core::ObservedTokens::new(Some(input), Some(output), None, None, None),
        Some(ocp_pipeline_core::ObservedCost::from_decimal_lexeme(
            format!("0.{cost:06}"),
        )),
        None,
        None,
    );
    record_from_observation(
        UsageRecordId::new(id),
        &observation,
        Attribution::new(
            UserId::new(user),
            DownstreamKeyId::new(key),
            KeyId::new("uk-1"),
            SessionId::new("ses-1"),
        ),
        RequestTiming::new(ts_ms, Some(100), 1_000),
        UsageStatus::Completed,
    )
    .expect("valid record")
}

fn policy(pairs: &[(Dimension, QuotaBound)]) -> QuotaPolicy {
    QuotaPolicy::from_dimensions(pairs.iter().cloned().collect::<BTreeMap<_, _>>())
}

fn finite(n: u64) -> QuotaBound {
    QuotaBound::Finite(n)
}

#[tokio::test]
async fn set_private_policy_requires_admin_and_applies() {
    let service = harness();
    let user = UserId::new("user-1");
    let denied = service
        .set_private_policy(&member_identity(), &user, None)
        .await;
    assert_eq!(
        denied.err(),
        Some(ConsoleError::Forbidden),
        "case=member forbidden"
    );
    service
        .set_private_policy(
            &admin_identity(),
            &user,
            Some(policy(&[(Dimension::CostTotal, finite(99))])),
        )
        .await
        .expect("set");
    let view = service
        .admin_member(&admin_identity(), &user)
        .await
        .expect("detail");
    let stored = view.private_policy.expect("policy present");
    assert_eq!(
        stored.get(&Dimension::CostTotal),
        Some(finite(99)),
        "case=policy roundtrip"
    );
}

#[tokio::test]
async fn admin_members_list_composes_quota_and_identity() {
    let service = harness();
    let member = Member::new(
        UserId::new("user-1"),
        "clerk-sub-1".to_owned(),
        "an@example.com".to_owned(),
        "An Nguyen".to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    service
        .storage()
        .upsert_member(&member)
        .await
        .expect("upsert");
    service
        .set_private_policy(
            &admin_identity(),
            &UserId::new("user-1"),
            Some(policy(&[(Dimension::TokensTotal, finite(1_000))])),
        )
        .await
        .expect("policy");
    service
        .storage()
        .append_usage(usage_record(
            "m1",
            "user-1",
            "k1",
            "kimi-k3",
            NOW * 1_000 - 60_000,
            400,
            100,
            0,
        ))
        .await
        .expect("append");
    let rows = service
        .admin_members_list(&admin_identity())
        .await
        .expect("list");
    assert_eq!(rows.len(), 1, "case=one member");
    let row = &rows[0];
    assert_eq!(row.display_name, "An Nguyen", "case=name");
    assert_eq!(row.email, "an@example.com", "case=email");
    assert_eq!(row.month_tokens, 500, "case=month tokens");
    assert_eq!(row.progress.percent, 50, "case=progress percent");
    assert!(row.private_policy.is_some(), "case=private policy present");
}

#[tokio::test]
async fn admin_teams_list_and_detail_use_real_roster() {
    let service = harness();
    let member = Member::new(
        UserId::new("user-1"),
        "clerk-sub-1".to_owned(),
        "an@example.com".to_owned(),
        "An Nguyen".to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    service
        .storage()
        .upsert_member(&member)
        .await
        .expect("upsert");
    let team_id = service
        .create_team(
            &admin_identity(),
            "eng".to_owned(),
            policy(&[(Dimension::TokensTotal, finite(10_000))]),
        )
        .await
        .expect("team");
    service
        .add_team_member(&admin_identity(), &team_id, &UserId::new("user-1"))
        .await
        .expect("add");
    service
        .storage()
        .append_usage(usage_record(
            "t1",
            "user-1",
            "k1",
            "kimi-k3",
            NOW * 1_000 - 60_000,
            200,
            100,
            0,
        ))
        .await
        .expect("append");
    let rows = service
        .admin_teams_list(&admin_identity())
        .await
        .expect("list");
    assert_eq!(rows.len(), 1, "case=one team");
    assert_eq!(rows[0].name, "eng", "case=team name");
    assert_eq!(rows[0].member_count, 1, "case=member count");
    assert_eq!(rows[0].month_burn_tokens, 300, "case=burn informational");

    let detail = service
        .admin_team_detail(&admin_identity(), &team_id)
        .await
        .expect("detail")
        .expect("team exists");
    assert_eq!(detail.members.len(), 1, "case=one member row");
    assert_eq!(
        detail.members[0].display_name, "An Nguyen",
        "case=name resolved"
    );
    assert_eq!(detail.members[0].month_tokens, 300, "case=member tokens");
    let missing = service
        .admin_team_detail(&admin_identity(), &ocp_kernel_accounts::TeamId::new("nope"))
        .await
        .expect("missing ok");
    assert!(missing.is_none(), "case=unknown team none");
}

#[tokio::test]
async fn quota_sources_label_teams_by_real_name() {
    let service = harness();
    let user = UserId::new("user-1");
    let team_id = service
        .create_team(
            &admin_identity(),
            "engineering".to_owned(),
            policy(&[(Dimension::TokensTotal, finite(5_000))]),
        )
        .await
        .expect("team");
    provision(service.storage(), "user-1").await;
    service
        .add_team_member(&admin_identity(), &team_id, &user)
        .await
        .expect("add");
    let (_quota, sources) = crate::quota_view::compose_virtual_quota(service.storage(), &user)
        .await
        .expect("compose");
    assert_eq!(sources.len(), 1, "case=one source");
    assert_eq!(sources[0].0, "engineering", "case=real team name label");
}
