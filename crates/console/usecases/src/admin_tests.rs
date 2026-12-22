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
use ocp_storage_contract::{AccountStore, QuotaStore, UsageStore};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

use crate::{
    ClockSource, ConsoleError, ConsoleIdentity, ConsoleUseCases, Period, RandomnessSource,
};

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
        .admin_member(&admin_identity(), &user, Period::MonthToDate, None)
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
            Some(policy(&[(Dimension::CostTotal, finite(1_000))])),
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
            500,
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
    assert_eq!(row.cost_progress.percent, 50, "case=progress percent");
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
            policy(&[(Dimension::CostTotal, finite(10_000))]),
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
            125,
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
    assert_eq!(
        rows[0].month_burn_cost_micro_usd, 125,
        "case=cost burn micro-USD"
    );

    let detail = service
        .admin_team_detail(&admin_identity(), &team_id, Period::MonthToDate, None)
        .await
        .expect("detail")
        .expect("team exists");
    assert_eq!(detail.members.len(), 1, "case=one member row");
    assert_eq!(
        detail.members[0].display_name, "An Nguyen",
        "case=name resolved"
    );
    assert_eq!(detail.members[0].month_tokens, 300, "case=member tokens");
    assert_eq!(
        detail.members[0].month_cost_micro_usd, 125,
        "case=member cost micro-USD"
    );
    let missing = service
        .admin_team_detail(
            &admin_identity(),
            &ocp_kernel_accounts::TeamId::new("nope"),
            Period::MonthToDate,
            None,
        )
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
            policy(&[(Dimension::CostTotal, finite(5_000))]),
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

#[tokio::test]
async fn team_update_and_delete_lifecycle_preserves_id_and_cascades_memberships() {
    let kimi = ocp_kernel_quota::ModelId::new("kimi-k3").expect("model id");
    let service = harness();
    provision(service.storage(), "user-1").await;
    let team_id = service
        .create_team(
            &admin_identity(),
            "engineering".to_owned(),
            policy(&[
                (Dimension::CostTotal, finite(50_000_000)),
                (Dimension::CostModel(kimi.clone()), finite(2_000_000)),
            ]),
        )
        .await
        .expect("team");
    service
        .add_team_member(&admin_identity(), &team_id, &UserId::new("user-1"))
        .await
        .expect("add");

    let updated_policy = policy(&[(Dimension::CostTotal, finite(75_000_000))]);
    service
        .update_team(
            &admin_identity(),
            &team_id,
            "platform".to_owned(),
            updated_policy,
        )
        .await
        .expect("update");
    let detail = service
        .admin_team_detail(&admin_identity(), &team_id, Period::MonthToDate, None)
        .await
        .expect("detail")
        .expect("team exists");
    assert_eq!(detail.name, "platform", "case=name updated");
    assert_eq!(
        detail.policy.get(&Dimension::CostTotal),
        Some(QuotaBound::Finite(75_000_000)),
        "case=cost policy updated"
    );
    assert_eq!(
        detail.policy.get(&Dimension::CostModel(kimi)),
        None,
        "case=omitted model dimension removed"
    );

    let other = service
        .create_team(&admin_identity(), "other".to_owned(), policy(&[]))
        .await
        .expect("second team");
    let conflict = service
        .update_team(&admin_identity(), &team_id, "other".to_owned(), policy(&[]))
        .await;
    assert!(
        matches!(conflict, Err(ConsoleError::Conflict)),
        "case=duplicate rename conflicts"
    );
    let member_delete = service.delete_team(&member_identity(), &other).await;
    assert!(
        matches!(member_delete, Err(ConsoleError::Forbidden)),
        "case=non-admin cannot delete"
    );
    service
        .delete_team(&admin_identity(), &other)
        .await
        .expect("delete second team");

    service
        .delete_team(&admin_identity(), &team_id)
        .await
        .expect("delete team");
    assert!(
        service
            .storage()
            .find_team(&team_id)
            .await
            .expect("find")
            .is_none(),
        "case=team removed"
    );
    assert!(
        service
            .storage()
            .memberships_for_team(&team_id)
            .await
            .expect("memberships")
            .is_empty(),
        "case=memberships cascaded"
    );
    let missing = service.delete_team(&admin_identity(), &team_id).await;
    assert!(
        matches!(missing, Err(ConsoleError::NotFound)),
        "case=deleting missing team reports not found"
    );
}

#[tokio::test]
async fn team_detail_candidates_are_active_non_members_sorted_by_display_name() {
    let service = harness();
    let seed = |user: &str, name: &str, email: &str, enabled: bool| {
        Member::new(
            UserId::new(user),
            format!("sub-{user}"),
            email.to_owned(),
            name.to_owned(),
            Role::Member,
            enabled,
            None,
        )
        .expect("valid member")
    };
    for member in [
        seed("user-a", "Zoe", "zoe@example.com", true),
        seed("user-b", "alice", "alice@example.com", true),
        seed("user-c", "Disabled", "disabled@example.com", false),
    ] {
        service
            .storage()
            .upsert_member(&member)
            .await
            .expect("seed member");
    }
    let team_id = service
        .create_team(&admin_identity(), "eng".to_owned(), policy(&[]))
        .await
        .expect("team");
    service
        .add_team_member(&admin_identity(), &team_id, &UserId::new("user-a"))
        .await
        .expect("add existing");
    let detail = service
        .admin_team_detail(&admin_identity(), &team_id, Period::MonthToDate, None)
        .await
        .expect("detail")
        .expect("team");
    let candidates: Vec<(&str, &str)> = detail
        .available_members
        .iter()
        .map(|row| (row.user_id.as_str(), row.display_name.as_str()))
        .collect();
    assert_eq!(
        candidates,
        vec![("user-b", "alice")],
        "case=current and disabled members excluded; active non-member listed by display name"
    );
    assert_eq!(
        detail.available_members[0].email, "alice@example.com",
        "case=candidate email carried for disambiguation"
    );
}

#[tokio::test]
async fn fleet_identity_and_cost_progress_use_roster_and_cost_primary() {
    let service = harness();
    provision(service.storage(), "user-1").await;
    service
        .set_private_policy(
            &admin_identity(),
            &UserId::new("user-1"),
            Some(policy(&[(Dimension::CostTotal, finite(1_000_000))])),
        )
        .await
        .expect("set policy");
    service
        .storage()
        .append_usage(usage_record(
            "f1",
            "user-1",
            "k1",
            "kimi-k3",
            NOW * 1_000 - 60_000,
            100,
            50,
            500_000,
        ))
        .await
        .expect("append");

    let fleet = service
        .admin_fleet(&admin_identity(), crate::Period::Hours24)
        .await
        .expect("fleet");
    assert_eq!(fleet.members.len(), 1, "case=fleet row");
    assert_eq!(
        fleet.members[0].display_name, "user-1",
        "case=fleet display name from roster"
    );
    assert_eq!(
        fleet.members[0].email, "user-1@example.com",
        "case=fleet email from roster"
    );

    let detail = service
        .admin_member(
            &admin_identity(),
            &UserId::new("user-1"),
            Period::MonthToDate,
            None,
        )
        .await
        .expect("detail");
    assert_eq!(
        detail.cost.limit,
        Some(1_000_000),
        "case=cost limit surfaced"
    );
    assert_eq!(detail.cost.used, 500_000, "case=cost used surfaced");
    assert_eq!(detail.cost.percent, 50, "case=cost progress percent");

    let rows = service
        .admin_members_list(&admin_identity())
        .await
        .expect("members");
    assert_eq!(
        rows[0].cost_progress.limit,
        Some(1_000_000),
        "case=list cost progress matches detail"
    );
    assert_eq!(rows[0].cost_progress.percent, 50, "case=list cost percent");
    assert_eq!(
        fleet.provider_comparison.len(),
        1,
        "case=provider comparison row"
    );
    assert_eq!(fleet.provider_comparison[0].model, "kimi-k3");
    assert_eq!(fleet.provider_comparison[0].provider, "opencode-go");
    assert_eq!(fleet.provider_comparison[0].requests, 1);
}

#[tokio::test]
async fn set_member_trace_enabled_requires_admin_and_surfaces_on_views() {
    let service = harness();
    let user = UserId::new("user-1");
    provision(service.storage(), "user-1").await;
    let member_id = ConsoleIdentity::new(user.clone(), Role::Member, "s".to_owned());

    assert_eq!(
        service
            .set_member_trace_enabled(&member_id, &user, true)
            .await,
        Err(ConsoleError::Forbidden),
        "case=member forbidden"
    );
    assert_eq!(
        service
            .set_member_trace_enabled(&admin_identity(), &UserId::new("missing"), true)
            .await,
        Err(ConsoleError::NotFound),
        "case=missing member 404s"
    );

    service
        .set_member_trace_enabled(&admin_identity(), &user, true)
        .await
        .expect("enable");
    let detail = service
        .admin_member(&admin_identity(), &user, Period::MonthToDate, None)
        .await
        .expect("detail");
    assert!(detail.trace_enabled, "case=detail shows trace_enabled");
    let rows = service
        .admin_members_list(&admin_identity())
        .await
        .expect("members");
    assert!(rows[0].trace_enabled, "case=list shows trace_enabled");
}

async fn seed_member(
    service: &ConsoleUseCases<InMemoryStorage, NoopUpstream>,
    user: &str,
    role: Role,
    enabled: bool,
) {
    let member = Member::new(
        UserId::new(user),
        format!("sub-{user}"),
        format!("{user}@example.com"),
        user.to_owned(),
        role,
        enabled,
        None,
    )
    .expect("valid member");
    service
        .storage()
        .upsert_member(&member)
        .await
        .expect("seed member");
}

#[tokio::test]
async fn set_member_role_grants_and_revokes_admin() {
    let service = harness();
    let user = UserId::new("user-1");
    seed_member(&service, "user-1", Role::Member, true).await;

    assert_eq!(
        service
            .set_member_role(&member_identity(), &user, Role::Admin)
            .await,
        Err(ConsoleError::Forbidden),
        "case=member forbidden"
    );
    assert_eq!(
        service
            .set_member_role(&admin_identity(), &UserId::new("missing"), Role::Admin)
            .await,
        Err(ConsoleError::NotFound),
        "case=missing member 404s"
    );

    service
        .set_member_role(&admin_identity(), &user, Role::Admin)
        .await
        .expect("grant");
    let stored = service
        .storage()
        .find_member(&user)
        .await
        .expect("find")
        .expect("member");
    assert_eq!(stored.role(), Role::Admin, "case=role stored");
    assert!(stored.enabled(), "case=enablement untouched");

    // user-1 is now the only active admin: revocation hits the last-admin
    // guard until another active admin exists.
    assert_eq!(
        service
            .set_member_role(&admin_identity(), &user, Role::Member)
            .await,
        Err(ConsoleError::Conflict),
        "case=last admin revoke conflicts"
    );
    seed_member(&service, "backup-admin", Role::Admin, true).await;
    service
        .set_member_role(&admin_identity(), &user, Role::Member)
        .await
        .expect("revoke");
    let stored = service
        .storage()
        .find_member(&user)
        .await
        .expect("find")
        .expect("member");
    assert_eq!(stored.role(), Role::Member, "case=role revoked");

    let detail = service
        .admin_member(&admin_identity(), &user, Period::MonthToDate, None)
        .await
        .expect("detail");
    assert_eq!(detail.role, Role::Member, "case=detail shows role");
    assert!(detail.enabled, "case=detail shows enabled");
    assert!(detail.provisioned, "case=detail shows provisioned");
}

#[tokio::test]
async fn set_member_enabled_toggles_access() {
    let service = harness();
    let user = UserId::new("user-1");
    seed_member(&service, "user-1", Role::Member, false).await;

    assert_eq!(
        service
            .set_member_enabled(&member_identity(), &user, true)
            .await,
        Err(ConsoleError::Forbidden),
        "case=member forbidden"
    );

    service
        .set_member_enabled(&admin_identity(), &user, true)
        .await
        .expect("enable");
    let stored = service
        .storage()
        .find_member(&user)
        .await
        .expect("find")
        .expect("member");
    assert!(stored.enabled(), "case=enabled stored");

    service
        .set_member_enabled(&admin_identity(), &user, false)
        .await
        .expect("disable");
    let detail = service
        .admin_member(&admin_identity(), &user, Period::MonthToDate, None)
        .await
        .expect("detail");
    assert!(!detail.enabled, "case=detail shows disabled");
    let rows = service
        .admin_members_list(&admin_identity())
        .await
        .expect("members");
    assert!(!rows[0].enabled, "case=list shows disabled");
}

#[tokio::test]
async fn member_flag_guards_block_self_and_last_active_admin() {
    let service = harness();
    let self_id = UserId::new("admin-1");
    let sole = UserId::new("sole-admin");
    // The caller identity is not a stored member; `sole-admin` is the only
    // active admin in storage.
    seed_member(&service, "sole-admin", Role::Admin, true).await;

    // Self demotion and self deactivation are always forbidden.
    assert_eq!(
        service
            .set_member_role(&admin_identity(), &self_id, Role::Member)
            .await,
        Err(ConsoleError::Forbidden),
        "case=self demote forbidden"
    );
    assert_eq!(
        service
            .set_member_enabled(&admin_identity(), &self_id, false)
            .await,
        Err(ConsoleError::Forbidden),
        "case=self deactivate forbidden"
    );

    // The last active admin cannot be demoted or deactivated by anyone.
    assert_eq!(
        service
            .set_member_role(&admin_identity(), &sole, Role::Member)
            .await,
        Err(ConsoleError::Conflict),
        "case=last admin demote conflicts"
    );
    assert_eq!(
        service
            .set_member_enabled(&admin_identity(), &sole, false)
            .await,
        Err(ConsoleError::Conflict),
        "case=last admin deactivate conflicts"
    );

    // A second active admin lifts the guard while it lasts: deactivating it
    // leaves `sole-admin` as the last active admin again.
    seed_member(&service, "backup-admin", Role::Admin, true).await;
    service
        .set_member_enabled(&admin_identity(), &UserId::new("backup-admin"), false)
        .await
        .expect("deactivate backup while sole active");
    assert_eq!(
        service
            .set_member_role(&admin_identity(), &sole, Role::Member)
            .await,
        Err(ConsoleError::Conflict),
        "case=sole last again"
    );
    service
        .set_member_enabled(&admin_identity(), &UserId::new("backup-admin"), true)
        .await
        .expect("reactivate backup");
    service
        .set_member_role(&admin_identity(), &sole, Role::Member)
        .await
        .expect("demote sole with backup active");
}
