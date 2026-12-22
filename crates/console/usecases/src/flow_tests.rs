//! Flow tests: tokens, history pagination, admin fleet, team editing over the in-memory storage adapter.
//!
//! Composition correctness is cross-checked against the kernel `virtual_quota`
//! oracle rather than restating the formula (`verification.md` rule 5).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ocp_kernel_accounts::{DownstreamKeyId, Role, TokenName, UserId};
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

use crate::{
    ClockSource, ConsoleError, ConsoleIdentity, ConsoleUseCases, LiveRequest, LiveRequestLog,
    Period, RandomnessSource,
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
async fn token_lifecycle_create_list_revoke() {
    let service = harness();
    let identity = member_identity();
    let creation = service
        .create_token(&identity, TokenName::new("laptop").expect("name"))
        .await
        .expect("create");
    assert!(
        creation.plaintext().expose().starts_with("ocp_"),
        "case=shape"
    );
    let rows = service.list_tokens(&identity).await.expect("list");
    assert_eq!(rows.len(), 1, "case=one row");
    assert_eq!(rows[0].name, "laptop");
    assert!(rows[0].masked.starts_with("ocp_…"), "case=masked");
    assert!(
        !rows[0].masked.contains(creation.plaintext().expose()),
        "case=no plaintext"
    );
    assert!(rows[0].active);

    service
        .revoke_token(&identity, &rows[0].id)
        .await
        .expect("revoke");
    let rows = service.list_tokens(&identity).await.expect("list after");
    assert!(!rows[0].active, "case=revoked visible in window");

    let foreign = ConsoleIdentity::new(UserId::new("user-2"), Role::Member, "s".to_owned());
    let missing = service.revoke_token(&foreign, &rows[0].id).await;
    assert_eq!(
        missing,
        Err(ConsoleError::NotFound),
        "case=foreign member cannot revoke"
    );
}

#[tokio::test]
async fn token_regeneration_replaces_active_and_rejects_revoked_or_foreign() {
    let service = harness();
    let identity = member_identity();
    let created = service
        .create_token(&identity, TokenName::new("laptop").expect("name"))
        .await
        .expect("create");
    let old_id = created.metadata().id().clone();

    let foreign = ConsoleIdentity::new(UserId::new("user-2"), Role::Member, "s".to_owned());
    assert!(
        matches!(
            service.regenerate_token(&foreign, &old_id).await,
            Err(ConsoleError::NotFound)
        ),
        "case=foreign member cannot regenerate"
    );

    let regenerated = service
        .regenerate_token(&identity, &old_id)
        .await
        .expect("regenerate");
    assert_ne!(regenerated.metadata().id(), &old_id, "case=new id");
    assert_eq!(
        regenerated.metadata().name().as_str(),
        "laptop",
        "case=same name"
    );
    assert_ne!(
        regenerated.plaintext().expose(),
        created.plaintext().expose(),
        "case=new plaintext"
    );

    let rows = service.list_tokens(&identity).await.expect("list");
    let old_row = rows.iter().find(|r| r.id == old_id).expect("old row");
    let new_row = rows
        .iter()
        .find(|r| r.id == *regenerated.metadata().id())
        .expect("new row");
    assert!(!old_row.active, "case=old token revoked");
    assert!(new_row.active, "case=new token active");

    assert!(
        matches!(
            service.regenerate_token(&identity, &old_id).await,
            Err(ConsoleError::Conflict)
        ),
        "case=already revoked conflicts"
    );
}

#[tokio::test]
async fn token_creation_enforces_active_bound() {
    let service = harness();
    let identity = member_identity();
    for index in 0..20 {
        service
            .create_token(
                &identity,
                TokenName::new(format!("t{index}")).expect("name"),
            )
            .await
            .expect("create within bound");
    }
    let over = service
        .create_token(&identity, TokenName::new("one-too-many").expect("name"))
        .await;
    assert_eq!(
        over.err().map(|e| e.code()),
        Some("console_conflict"),
        "case=21st rejected"
    );
}

#[tokio::test]
async fn duplicate_active_token_name_conflicts() {
    let service = harness();
    let identity = member_identity();
    service
        .create_token(&identity, TokenName::new("ci").expect("name"))
        .await
        .expect("first");
    let dupe = service
        .create_token(&identity, TokenName::new("ci").expect("name"))
        .await;
    assert_eq!(
        dupe.err(),
        Some(ConsoleError::Conflict),
        "case=unique per member"
    );
}

#[derive(Default)]
struct FakeLiveLog(Mutex<Vec<LiveRequest>>);

impl LiveRequestLog for FakeLiveLog {
    fn recent_all(&self) -> Vec<LiveRequest> {
        self.0.lock().expect("lock").iter().rev().cloned().collect()
    }

    fn recent_for_user(&self, user: &UserId, limit: usize) -> Vec<LiveRequest> {
        self.0
            .lock()
            .expect("lock")
            .iter()
            .rev()
            .filter(|entry| &entry.user_id == user)
            .take(limit)
            .cloned()
            .collect()
    }
}

fn live_request(
    id: &str,
    user: &str,
    key: &str,
    model: &str,
    ts_ms: u64,
    input: u64,
    output: u64,
) -> LiveRequest {
    LiveRequest {
        id: id.to_owned(),
        timestamp_unix_ms: ts_ms,
        user_id: UserId::new(user),
        downstream_key_id: DownstreamKeyId::new(key),
        upstream_key_id: KeyId::new("uk1"),
        session_id: "ses".to_owned(),
        provider: "opencode-go".to_owned(),
        protocol: ProtocolFamily::AnthropicMessages,
        model: Some(model.to_owned()),
        input_tokens: Some(input),
        output_tokens: Some(output),
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_micro_usd: None,
        billing_source: None,
        allowance: None,
        status: UsageStatus::Completed,
        first_byte_ms: Some(10),
        total_ms: 100,
        request_body: None,
        response_body: None,
    }
}

#[tokio::test]
async fn request_history_paginates_with_cursor_over_store_data() {
    let live_log = Arc::new(FakeLiveLog::default());
    let service = harness().with_live_requests(Arc::clone(&live_log) as Arc<dyn LiveRequestLog>);
    let identity = member_identity();
    for index in 0..7u64 {
        let ts = NOW * 1_000 - (6 - index) * 60_000;
        live_log.0.lock().expect("lock").push(live_request(
            &format!("r{index}"),
            "user-1",
            "k1",
            "kimi-k3",
            ts,
            1,
            1,
        ));
    }
    let filters = crate::RequestFilters::default();
    let page1 = service
        .request_history(&identity, &filters, None, 3)
        .await
        .expect("page1");
    assert_eq!(page1.rows.len(), 3, "case=page size");
    assert_eq!(page1.rows[0].id, "r6", "case=newest first");
    let cursor = page1.next_cursor.clone().expect("more pages");
    let page2 = service
        .request_history(&identity, &filters, Some(&cursor), 3)
        .await
        .expect("page2");
    assert_eq!(page2.rows[0].id, "r3", "case=no overlap");
    let cursor2 = page2.next_cursor.clone().expect("one more page");
    let page3 = service
        .request_history(&identity, &filters, Some(&cursor2), 3)
        .await
        .expect("page3");
    assert_eq!(page3.rows.len(), 1, "case=tail partial");
    assert_eq!(page3.rows[0].id, "r0", "case=tail is oldest");
    assert_eq!(page3.next_cursor, None, "case=exhausted");
}

#[tokio::test]
async fn admin_fleet_ranks_members_and_requires_admin() {
    let service = harness();
    service
        .storage()
        .append_usage(usage_record(
            "a",
            "user-1",
            "k1",
            "kimi-k3",
            NOW * 1_000 - 60_000,
            100,
            0,
            10,
        ))
        .await
        .expect("append");
    service
        .storage()
        .append_usage(usage_record(
            "b",
            "user-2",
            "k2",
            "kimi-k3",
            NOW * 1_000 - 60_000,
            300,
            0,
            30,
        ))
        .await
        .expect("append");
    let denied = service
        .admin_fleet(&member_identity(), Period::Hours24)
        .await;
    assert_eq!(
        denied.err(),
        Some(ConsoleError::Forbidden),
        "case=member forbidden"
    );
    let fleet = service
        .admin_fleet(&admin_identity(), Period::Hours24)
        .await
        .expect("fleet");
    assert_eq!(fleet.members.len(), 2, "case=two members");
    assert_eq!(
        fleet.members[0].user_id, "user-2",
        "case=ranked by tokens desc"
    );
    assert_eq!(fleet.members[0].share_percent, 75, "case=share of total");
    // Fleet total consistency invariant: member shares sum to fleet totals.
    let sum: u64 = fleet.members.iter().map(|row| row.tokens).sum();
    assert_eq!(sum, 400, "case=fleet tokens equal sum of member tokens");
}

#[tokio::test]
async fn team_editing_flows_move_effective_quota() {
    let service = harness();
    let user = UserId::new("user-1");
    let team_id = service
        .create_team(
            &admin_identity(),
            "eng".to_owned(),
            policy(&[(Dimension::CostTotal, finite(5_000))]),
        )
        .await
        .expect("create team");
    provision(service.storage(), "user-1").await;
    service
        .add_team_member(&admin_identity(), &team_id, &user)
        .await
        .expect("add");
    let (composed, _) = crate::quota_view::compose_virtual_quota(service.storage(), &user)
        .await
        .expect("compose");
    assert_eq!(
        composed.get(&Dimension::CostTotal),
        Some(finite(5_000)),
        "case=membership applies at once"
    );
    service
        .remove_team_member(&admin_identity(), &team_id, &user)
        .await
        .expect("remove");
    let (composed, _) = crate::quota_view::compose_virtual_quota(service.storage(), &user)
        .await
        .expect("compose");
    assert!(
        !composed.has_sources(),
        "case=removal stops counting immediately"
    );
    let missing = service
        .remove_team_member(&admin_identity(), &team_id, &user)
        .await;
    assert_eq!(
        missing.err(),
        Some(ConsoleError::NotFound),
        "case=remove twice"
    );
}

fn roots() -> Vec<String> {
    vec!["root@example.com".to_owned()]
}

/// A member-role claim whose verified email is bootstrap-listed.
fn root_identity(user: &str) -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new(user), Role::Member, "sess-1".to_owned())
        .with_email(Some("root@example.com".to_owned()))
}

struct SpyDirectory {
    calls: Arc<Mutex<usize>>,
}

impl crate::IdentityDirectory for SpyDirectory {
    async fn profile(&self, subject: &str) -> Result<crate::IdentityProfile, ConsoleError> {
        *self.calls.lock().expect("test lock") += 1;
        Ok(crate::IdentityProfile::new(
            subject.to_owned(),
            "an@example.com".to_owned(),
            "An Nguyen".to_owned(),
        ))
    }
    async fn revoke_session(&self, _session_id: &str) -> Result<(), ConsoleError> {
        Ok(())
    }
}

#[tokio::test]
async fn lazy_provisioning_skips_backend_once_member_exists() {
    let service = harness();
    let calls = Arc::new(Mutex::new(0usize));
    let directory = SpyDirectory {
        calls: Arc::clone(&calls),
    };
    let identity = member_identity();
    crate::provision_member(service.storage(), &directory, &[], &identity)
        .await
        .expect("first sign-in provisions");
    crate::provision_member(service.storage(), &directory, &[], &identity)
        .await
        .expect("second request provisions lazily");
    assert_eq!(
        *calls.lock().expect("test lock"),
        1,
        "case=second request does not call the identity backend"
    );
}

#[tokio::test]
async fn existing_member_provision_upgrades_but_never_demotes_admin() {
    let service = harness();
    let calls = Arc::new(Mutex::new(0usize));
    let directory = SpyDirectory {
        calls: Arc::clone(&calls),
    };
    let member =
        crate::provision_member(service.storage(), &directory, &roots(), &member_identity())
            .await
            .expect("first sign-in provisions");
    assert_eq!(member.role(), Role::Member, "case=member role");
    assert!(!member.enabled(), "case=non-admin starts disabled");
    assert_eq!(
        *calls.lock().expect("test lock"),
        1,
        "case=initial-directory"
    );

    let promoted = root_identity("user-1");
    let member = crate::provision_member(service.storage(), &directory, &roots(), &promoted)
        .await
        .expect("role refresh provisions");
    assert_eq!(member.role(), Role::Admin, "case=promoted");
    assert_eq!(
        *calls.lock().expect("test lock"),
        1,
        "case=refresh-no-directory-call"
    );

    // Provisioning never demotes a stored admin: admin-set and
    // bootstrap-granted roles persist until an admin revokes them.
    let demoted =
        crate::provision_member(service.storage(), &directory, &roots(), &member_identity())
            .await
            .expect("member refresh provisions");
    assert_eq!(demoted.role(), Role::Admin, "case=admin never demoted");
}

#[tokio::test]
async fn admin_upgrade_preserves_member_flags() {
    let service = harness();
    let directory = SpyDirectory {
        calls: Arc::new(Mutex::new(0usize)),
    };
    let user = UserId::new("user-1");
    let storage = service.storage();
    crate::provision_member(storage, &directory, &roots(), &member_identity())
        .await
        .expect("first sign-in provisions");
    storage
        .set_member_trace_enabled(&user, true)
        .await
        .expect("trace on");
    let promoted = root_identity("user-1");
    let member = crate::provision_member(storage, &directory, &roots(), &promoted)
        .await
        .expect("upgrade");
    let stored = storage
        .find_member(&user)
        .await
        .expect("find")
        .expect("row");
    for (case, member) in [("returned", &member), ("stored", &stored)] {
        assert_eq!(member.role(), Role::Admin, "case={case} promoted");
        assert!(member.trace_enabled(), "case={case} trace preserved");
        assert!(!member.enabled(), "case={case} enablement untouched");
    }
}

#[tokio::test]
async fn bootstrap_admin_provisions_enabled() {
    let service = harness();
    let directory = SpyDirectory {
        calls: Arc::new(Mutex::new(0usize)),
    };
    let identity = root_identity("root");
    let member = crate::provision_member(service.storage(), &directory, &roots(), &identity)
        .await
        .expect("admin sign-in provisions");
    assert_eq!(member.role(), Role::Admin, "case=admin role");
    assert!(member.enabled(), "case=bootstrap admin enabled");
}

#[tokio::test]
async fn team_name_uniqueness_conflicts_on_create() {
    let service = harness();
    service
        .create_team(
            &admin_identity(),
            "eng".to_owned(),
            policy(&[(Dimension::CostTotal, finite(5_000))]),
        )
        .await
        .expect("first team");
    let duplicate = service
        .create_team(
            &admin_identity(),
            "eng".to_owned(),
            policy(&[(Dimension::CostTotal, finite(1_000))]),
        )
        .await;
    assert_eq!(
        duplicate.err(),
        Some(ConsoleError::Conflict),
        "case=duplicate name conflicts"
    );
}

#[tokio::test]
async fn add_team_member_requires_existing_member_and_team() {
    let service = harness();
    let team_id = service
        .create_team(
            &admin_identity(),
            "eng".to_owned(),
            policy(&[(Dimension::CostTotal, finite(5_000))]),
        )
        .await
        .expect("create team");
    let ghost = service
        .add_team_member(&admin_identity(), &team_id, &UserId::new("user-ghost"))
        .await;
    assert_eq!(
        ghost.err(),
        Some(ConsoleError::NotFound),
        "case=unprovisioned member rejected"
    );
    provision(service.storage(), "user-1").await;
    let no_team = service
        .add_team_member(
            &admin_identity(),
            &ocp_kernel_accounts::TeamId::new("team-nope"),
            &UserId::new("user-1"),
        )
        .await;
    assert_eq!(
        no_team.err(),
        Some(ConsoleError::NotFound),
        "case=unknown team rejected"
    );
}

#[tokio::test]
async fn admin_revokes_other_members_token() {
    let service = harness();
    let creation = service
        .create_token(&member_identity(), TokenName::new("ci-bot").expect("name"))
        .await
        .expect("create");
    let token_id = creation.metadata().id().clone();
    let forbidden = service
        .admin_revoke_token(&member_identity(), &UserId::new("user-1"), &token_id)
        .await;
    assert_eq!(
        forbidden.err(),
        Some(ConsoleError::Forbidden),
        "case=member cannot admin-revoke"
    );
    service
        .admin_revoke_token(&admin_identity(), &UserId::new("user-1"), &token_id)
        .await
        .expect("admin revokes");
    let rows = service.list_tokens(&member_identity()).await.expect("list");
    assert!(!rows[0].active, "case=token revoked");
    let cross = service
        .admin_revoke_token(&admin_identity(), &UserId::new("user-2"), &token_id)
        .await;
    assert_eq!(
        cross.err(),
        Some(ConsoleError::NotFound),
        "case=token id never crosses members"
    );
}

#[tokio::test]
async fn request_history_filters_actually_filter() {
    let live_log = Arc::new(FakeLiveLog::default());
    let service = harness().with_live_requests(Arc::clone(&live_log) as Arc<dyn LiveRequestLog>);
    let creation = service
        .create_token(&member_identity(), TokenName::new("laptop").expect("name"))
        .await
        .expect("create");
    let key_id = creation.metadata().id().as_str().to_owned();
    live_log.0.lock().expect("lock").push(live_request(
        "r1",
        "user-1",
        &key_id,
        "kimi-k3",
        NOW * 1_000 - 60_000,
        100,
        50,
    ));
    live_log.0.lock().expect("lock").push(live_request(
        "r2",
        "user-1",
        "other-key",
        "glm-5.3",
        NOW * 1_000 - 30_000,
        100,
        50,
    ));
    let identity = member_identity();

    let filters = crate::RequestFilters {
        model: Some("kimi-k3".to_owned()),
        ..Default::default()
    };
    let page = service
        .request_history(&identity, &filters, None, 25)
        .await
        .expect("history");
    assert_eq!(page.rows.len(), 1, "case=model filter excludes r2");
    assert_eq!(page.rows[0].id, "r1");

    let filters = crate::RequestFilters {
        token: Some(key_id.clone()),
        ..Default::default()
    };
    let page = service
        .request_history(&identity, &filters, None, 25)
        .await
        .expect("history");
    assert_eq!(page.rows.len(), 1, "case=token filter excludes r2");
    assert_eq!(page.rows[0].id, "r1");

    let filters = crate::RequestFilters {
        from_ms: Some(NOW * 1_000 - 45_000),
        ..Default::default()
    };
    let page = service
        .request_history(&identity, &filters, None, 25)
        .await
        .expect("history");
    assert_eq!(page.rows.len(), 1, "case=date filter excludes r1");
    assert_eq!(page.rows[0].id, "r2");

    let page = service
        .request_history(&identity, &crate::RequestFilters::default(), None, 25)
        .await
        .expect("history");
    assert_eq!(page.rows.len(), 2, "case=no filters returns both");
}

#[tokio::test]
async fn set_token_trace_enabled_enforces_ownership_and_persists() {
    let service = harness();
    let owner = member_identity();
    let foreign = ConsoleIdentity::new(UserId::new("user-2"), Role::Member, "s".to_owned());
    let creation = service
        .create_token(&owner, TokenName::new("dev").expect("name"))
        .await
        .expect("create");
    let token_id = creation.metadata().id().clone();

    assert_eq!(
        service
            .set_token_trace_enabled(&foreign, &token_id, true)
            .await,
        Err(ConsoleError::NotFound),
        "case=foreign member rejected"
    );

    service
        .set_token_trace_enabled(&owner, &token_id, true)
        .await
        .expect("owner enable");
    let rows = service.list_tokens(&owner).await.expect("list");
    assert!(rows[0].trace_enabled, "case=persisted true");

    service
        .set_token_trace_enabled(&admin_identity(), &token_id, false)
        .await
        .expect("admin disable");
    let rows = service.list_tokens(&owner).await.expect("list");
    assert!(!rows[0].trace_enabled, "case=admin disabled");
}
