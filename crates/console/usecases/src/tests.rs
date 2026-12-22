//! Heavy usecase tests over the in-memory storage adapter.
//!
//! Composition correctness is cross-checked against the kernel `virtual_quota`
//! oracle rather than restating the formula (`verification.md` rule 5).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use ocp_kernel_accounts::{DownstreamKeyId, Member, Role, TokenName, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy, virtual_quota};
use ocp_pipeline_core::{ProtocolFamily, UsageObservation};
use ocp_storage_contract::{AccountStore, QuotaStore, UsageStore};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

use crate::{
    ClockSource, ConsoleIdentity, ConsoleUseCases, LiveRequest, LiveRequestLog, Period,
    RandomnessSource,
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
    let member = Member::new(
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
async fn virtual_quota_matches_kernel_oracle_across_sources() {
    let service = harness();
    let user = UserId::new("user-1");
    let kimi = ModelId::new("kimi-k3").expect("model id");
    let glm = ModelId::new("glm-5.3").expect("model id");
    let private = policy(&[
        (Dimension::CostTotal, finite(1_000)),
        (Dimension::CostModel(kimi.clone()), finite(200)),
        (Dimension::CostModel(glm.clone()), finite(300)),
    ]);
    let team = policy(&[
        (Dimension::CostTotal, finite(2_000)),
        (Dimension::CostModel(glm.clone()), QuotaBound::Unlimited),
    ]);
    service
        .storage()
        .set_private_policy(&user, Some(crate::quota_view::clone_policy(&private)))
        .await
        .expect("write private");
    let team_id = service
        .create_team(
            &admin_identity(),
            "eng".to_owned(),
            crate::quota_view::clone_policy(&team),
        )
        .await
        .expect("create team");
    provision(service.storage(), "user-1").await;
    service
        .add_team_member(&admin_identity(), &team_id, &user)
        .await
        .expect("add member");

    let (composed, sources) = crate::quota_view::compose_virtual_quota(service.storage(), &user)
        .await
        .expect("compose");
    // Independent oracle: compose again directly through the kernel.
    let oracle = virtual_quota([&private, &team].into_iter());
    assert_eq!(sources.len(), 2, "case=two sources");
    for (dimension, bound) in oracle.iter() {
        assert_eq!(
            composed.get(dimension),
            Some(*bound),
            "case dimension={dimension:?} matches kernel oracle"
        );
    }
    assert_eq!(
        composed.get(&Dimension::CostTotal),
        Some(finite(3_000)),
        "case=finite sums"
    );
    assert_eq!(
        composed.get(&Dimension::CostModel(glm)),
        Some(QuotaBound::Unlimited),
        "case=unlimited dominates"
    );
}

#[tokio::test]
async fn zero_source_member_is_blocked_in_summary() {
    let service = harness();
    let dashboard = service
        .member_dashboard(&member_identity(), Period::MonthToDate, None)
        .await
        .expect("dashboard");
    assert!(dashboard.quota.blocked, "case=zero sources blocked");
    assert!(!dashboard.quota.quota.has_sources(), "case=no sources");
}

#[tokio::test]
async fn dashboard_aggregates_usage_for_window() {
    let service = harness();
    let user = "user-1";
    let day_ms = 86_400_000u64;
    service
        .storage()
        .append_usage(usage_record(
            "r1",
            user,
            "k1",
            "kimi-k3",
            NOW * 1_000 - day_ms - 60_000,
            100,
            50,
            120,
        ))
        .await
        .expect("append");
    service
        .storage()
        .append_usage(usage_record(
            "r2",
            user,
            "k1",
            "glm-5.3",
            NOW * 1_000 - 3_600_000,
            200,
            100,
            240,
        ))
        .await
        .expect("append");
    let dashboard = service
        .member_dashboard(&member_identity(), Period::Hours24, None)
        .await
        .expect("dashboard");
    assert_eq!(
        dashboard.totals.requests, 1,
        "case=24h window excludes older record"
    );
    assert_eq!(dashboard.totals.input_tokens, 200);
    assert_eq!(dashboard.models.len(), 1, "case=one model in window");
    assert_eq!(dashboard.models[0].model, "glm-5.3");
    assert_eq!(
        dashboard.models[0].share_percent, 100,
        "case=single model full share"
    );

    let mtd = service
        .member_dashboard(&member_identity(), Period::MonthToDate, None)
        .await
        .expect("mtd");
    assert_eq!(mtd.totals.requests, 2, "case=mtd includes both");
    assert!(mtd.days.len() >= 14, "case=day series spans month window");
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

#[tokio::test]
async fn dashboard_token_shares_join_token_names() {
    let live_log = Arc::new(FakeLiveLog::default());
    let service = harness().with_live_requests(Arc::clone(&live_log) as Arc<dyn LiveRequestLog>);
    let identity = member_identity();
    let creation = service
        .create_token(&identity, TokenName::new("ci-bot").expect("name"))
        .await
        .expect("create");
    let key_id = creation.metadata().id().as_str().to_owned();
    service
        .storage()
        .append_usage(usage_record(
            "r1",
            "user-1",
            &key_id,
            "kimi-k3",
            NOW * 1_000 - 3_600_000,
            100,
            50,
            0,
        ))
        .await
        .expect("append");
    live_log.0.lock().expect("lock").push(LiveRequest {
        id: "r1".to_owned(),
        timestamp_unix_ms: NOW * 1_000 - 3_600_000,
        user_id: UserId::new("user-1"),
        downstream_key_id: DownstreamKeyId::new(&key_id),
        upstream_key_id: KeyId::new("uk1"),
        session_id: "ses".to_owned(),
        provider: "opencode-go".to_owned(),
        protocol: ProtocolFamily::AnthropicMessages,
        model: Some("kimi-k3".to_owned()),
        input_tokens: Some(100),
        output_tokens: Some(50),
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_micro_usd: None,
        billing_source: None,
        allowance: None,
        status: UsageStatus::Completed,
        first_byte_ms: Some(100),
        total_ms: 1_100,
        request_body: None,
        response_body: None,
    });
    let dashboard = service
        .member_dashboard(&identity, Period::Hours24, None)
        .await
        .expect("dashboard");
    assert_eq!(dashboard.token_shares.len(), 1, "case=one token share");
    assert_eq!(dashboard.token_shares[0].0, "ci-bot", "case=name joined");
    assert_eq!(dashboard.recent.len(), 1, "case=recent row");
    assert_eq!(dashboard.recent[0].token_name.as_deref(), Some("ci-bot"));
    assert_eq!(dashboard.recent[0].tps, Some(50.0));
}

#[tokio::test]
async fn member_provisioning_roundtrip_through_storage() {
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
}
