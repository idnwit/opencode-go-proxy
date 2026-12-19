//! Team usage assembly tests: query-time fan-out over current members,
//! derivation honesty, model filtering, and empty-team anatomy.

use std::sync::{Arc, Mutex};

use ocp_kernel_accounts::DownstreamKeyId;
use ocp_kernel_accounts::{Member, Role, Team, TeamId, TeamMembership, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageStatus;
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_metrics_engine::{IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{
    AccountStore, QuotaStore, TimeSeriesStore, UsageRollupDelta, UsageStore,
};
use ocp_storage_inmem::InMemoryStorage;
use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

use crate::live_requests::{LiveRequest, LiveRequestLog};
use crate::{ClockSource, ConsoleIdentity, ConsoleUseCases, Period, RandomnessSource};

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
        _r: UpstreamRequest,
        _c: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        Err(UpstreamError::Unreachable)
    }
    async fn model_catalog(&self, _c: &UpstreamCredential) -> Result<ModelCatalog, UpstreamError> {
        Ok(ModelCatalog::from_bytes(b"{}".to_vec()))
    }
    async fn usage(&self, _c: &UpstreamCredential) -> Result<UpstreamUsage, UpstreamError> {
        Ok(UpstreamUsage::new(None, None, None))
    }
}

fn harness() -> ConsoleUseCases<InMemoryStorage, NoopUpstream> {
    let counter = Arc::new(Mutex::new(0u8));
    let randomness: RandomnessSource = Box::new(move || {
        let mut guard = counter.lock().expect("lock");
        *guard = guard.wrapping_add(1);
        let mut bytes = [0u8; 32];
        bytes[0] = *guard;
        bytes[31] = guard.wrapping_mul(17);
        bytes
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

fn admin() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("admin-1"), Role::Admin, "sess-2".to_owned())
}

fn member_identity() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "sess-1".to_owned())
}

async fn provision<S: AccountStore>(storage: &S, user: &str) {
    let record = Member::new(
        UserId::new(user),
        format!("sub-{user}"),
        format!("{user}@example.com"),
        user.to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("member");
    storage.upsert_member(&record).await.expect("provision");
}

fn rollup(
    user: &str,
    model: &str,
    input: u64,
    output: u64,
    cache_read: u64,
    cost: u64,
) -> UsageRollupDelta {
    UsageRollupDelta::new(
        "2024-02-15".to_owned(),
        UserId::new(user),
        DownstreamKeyId::new("k-1"),
        Some(model.to_owned()),
        ProtocolFamily::AnthropicMessages,
        3,
        input,
        output,
        0,
        cache_read,
        0,
        cost,
        0,
    )
}

fn tokens_point(user: &str, model: &str, ts: u64, count: u64) -> IngestPoint {
    let labels = LabelSet::new(vec![
        Label::new("user_id", user).expect("label"),
        Label::new("model", model).expect("label"),
        Label::new("token_kind", "input").expect("label"),
    ])
    .expect("set");
    IngestPoint {
        series: SeriesKey::new(MetricName::new("ocp_tokens_total").expect("metric"), labels),
        timestamp_unix_s: ts,
        value: SampleValue::Counter(count),
    }
}

async fn seed_batch<S: TimeSeriesStore>(storage: &S, batch: &str, points: &[IngestPoint]) {
    storage
        .ingest_batch(batch, NOW, points)
        .await
        .expect("ingest");
    storage
        .compact_and_prune(NOW, 7 * 86_400)
        .await
        .expect("compact");
}

/// Seeds a team with a $1/member cost cap and two provisioned members.
async fn seed_team_with_members<S>(storage: &S, team: &str, members: &[&str])
where
    S: QuotaStore + AccountStore,
{
    let policy = QuotaPolicy::from_dimensions(
        [(Dimension::CostTotal, QuotaBound::Finite(1_000_000))]
            .into_iter()
            .collect(),
    );
    let record = Team::new(TeamId::new(team), "eng".to_owned(), policy, NOW).expect("team");
    storage.upsert_team(&record).await.expect("team store");
    for user in members {
        provision(storage, user).await;
        storage
            .upsert_membership(&TeamMembership::new(
                TeamId::new(team),
                UserId::new(*user),
                NOW,
            ))
            .await
            .expect("membership");
    }
}

#[tokio::test]
async fn team_usage_fans_out_over_current_members() {
    let service = harness();
    seed_team_with_members(service.storage(), "team-1", &["user-1", "user-2"]).await;
    service
        .storage()
        .upsert_usage_rollups(
            "b-rollups",
            &[
                rollup("user-1", "kimi-k3", 1_000, 200, 600, 100_000),
                rollup("user-2", "glm-5", 3_000, 600, 0, 300_000),
                // A non-member's usage never enters team burn.
                rollup("user-9", "kimi-k3", 9_000, 9_000, 0, 900_000),
            ],
        )
        .await
        .expect("rollups");

    let view = service
        .admin_team_detail(&admin(), &TeamId::new("team-1"), Period::MonthToDate, None)
        .await
        .expect("detail")
        .expect("team exists");

    assert_eq!(view.usage.totals.requests, 6, "case=requests sum");
    assert_eq!(view.usage.totals.input_tokens, 4_000, "case=input sum");
    assert_eq!(
        view.usage.totals.cost_micro_usd, 400_000,
        "case=cost sum excludes non-member"
    );
    assert_eq!(view.usage.members.len(), 2, "case=two member rows");
    // user-2 tokens 3600 of team total 5400 -> ranked first with 66%.
    let first = &view.usage.members[0];
    assert_eq!(first.user_id.as_str(), "user-2", "case=ranked by tokens");
    assert_eq!(first.share_percent, 66, "case=share of team");
    // user-2 month cost 300_000 of the $1 (1_000_000 micro) cap -> 30%.
    assert_eq!(first.grant_used_percent, Some(30), "case=grant used");
    // Breakdown merges the same model across members but keeps models apart.
    assert_eq!(view.usage.breakdown.len(), 2, "case=two models");
}

#[tokio::test]
async fn team_traffic_unions_members_and_excludes_foreign_users() {
    let service = harness();
    seed_team_with_members(service.storage(), "team-1", &["user-1", "user-2"]).await;
    seed_batch(
        service.storage(),
        "b-ts",
        &[
            tokens_point("user-1", "kimi-k3", NOW - 3 * 3_600, 400),
            tokens_point("user-2", "kimi-k3", NOW - 5 * 60, 250),
            tokens_point("user-9", "kimi-k3", NOW - 5 * 60, 999),
        ],
    )
    .await;

    let view = service
        .admin_team_detail(&admin(), &TeamId::new("team-1"), Period::Hours24, None)
        .await
        .expect("detail")
        .expect("team exists");

    assert_eq!(view.usage.traffic.labels, vec!["kimi-k3".to_owned()]);
    let total: f64 = view.usage.traffic.series[0].iter().flatten().sum();
    assert_eq!(total, 650.0, "case=In matcher unions members only");
}

#[tokio::test]
async fn model_filter_applies_to_breakdown_not_totals() {
    let service = harness();
    seed_team_with_members(service.storage(), "team-1", &["user-1"]).await;
    service
        .storage()
        .upsert_usage_rollups(
            "b-rollups",
            &[
                rollup("user-1", "kimi-k3", 1_000, 200, 0, 100_000),
                rollup("user-1", "glm-5", 3_000, 600, 0, 300_000),
            ],
        )
        .await
        .expect("rollups");

    let view = service
        .admin_team_detail(
            &admin(),
            &TeamId::new("team-1"),
            Period::MonthToDate,
            Some("kimi-k3".to_owned()),
        )
        .await
        .expect("detail")
        .expect("team exists");

    assert_eq!(view.usage.breakdown.len(), 1, "case=filtered breakdown");
    assert_eq!(view.usage.breakdown[0].model, "kimi-k3");
    assert_eq!(
        view.usage.models_available.len(),
        2,
        "case=unfiltered choices survive"
    );
    assert_eq!(
        view.usage.totals.input_tokens, 4_000,
        "case=KPI totals never filter"
    );
}

#[tokio::test]
async fn empty_team_renders_honest_zero_anatomy() {
    let service = harness();
    seed_team_with_members(service.storage(), "team-1", &[]).await;

    let view = service
        .admin_team_detail(&admin(), &TeamId::new("team-1"), Period::MonthToDate, None)
        .await
        .expect("detail")
        .expect("team exists");

    assert_eq!(view.usage.totals.requests, 0, "case=zero totals");
    assert!(view.usage.members.is_empty(), "case=no member rows");
    assert!(view.usage.breakdown.is_empty(), "case=empty breakdown");
    assert!(view.usage.traffic.labels.is_empty(), "case=empty traffic");
    assert!(view.usage.recent.is_empty(), "case=empty recent");
}

#[tokio::test]
async fn removing_a_member_retroactively_changes_team_burn() {
    let service = harness();
    seed_team_with_members(service.storage(), "team-1", &["user-1", "user-2"]).await;
    service
        .storage()
        .upsert_usage_rollups(
            "b-rollups",
            &[
                rollup("user-1", "kimi-k3", 1_000, 200, 0, 100_000),
                rollup("user-2", "glm-5", 3_000, 600, 0, 300_000),
            ],
        )
        .await
        .expect("rollups");
    service
        .remove_team_member(&admin(), &TeamId::new("team-1"), &UserId::new("user-2"))
        .await
        .expect("remove");

    let view = service
        .admin_team_detail(&admin(), &TeamId::new("team-1"), Period::MonthToDate, None)
        .await
        .expect("detail")
        .expect("team exists");
    assert_eq!(
        view.usage.totals.cost_micro_usd, 100_000,
        "case=removed member retroactively leaves team burn"
    );
}

struct FakeLiveLog(Mutex<Vec<LiveRequest>>);
impl LiveRequestLog for FakeLiveLog {
    fn recent_all(&self) -> Vec<LiveRequest> {
        self.0.lock().expect("lock").clone()
    }
    fn recent_for_user(&self, user: &UserId, limit: usize) -> Vec<LiveRequest> {
        self.0
            .lock()
            .expect("lock")
            .iter()
            .filter(|entry| &entry.user_id == user)
            .rev()
            .take(limit)
            .cloned()
            .collect()
    }
}

fn live_entry(id: &str, user: &str) -> LiveRequest {
    LiveRequest {
        id: id.to_owned(),
        timestamp_unix_ms: NOW * 1_000 - 60_000,
        user_id: UserId::new(user),
        downstream_key_id: DownstreamKeyId::new("k-1"),
        upstream_key_id: KeyId::new("uk-1"),
        session_id: "ses-1".to_owned(),
        provider: "opencode-go".to_owned(),
        protocol: ProtocolFamily::AnthropicMessages,
        model: Some("kimi-k3".to_owned()),
        input_tokens: Some(10),
        output_tokens: Some(5),
        reasoning_tokens: None,
        cache_read_tokens: None,
        cache_write_tokens: None,
        cost_micro_usd: Some(7),
        billing_source: None,
        allowance: None,
        status: UsageStatus::Completed,
        first_byte_ms: Some(100),
        total_ms: 900,
        request_body: None,
        response_body: None,
    }
}

#[tokio::test]
async fn recent_requests_fan_out_over_current_members() {
    let service = harness();
    seed_team_with_members(service.storage(), "team-1", &["user-1", "user-2"]).await;
    let log = Arc::new(FakeLiveLog(Mutex::new(vec![
        live_entry("r-1", "user-1"),
        live_entry("r-2", "user-2"),
        live_entry("r-9", "user-9"),
    ])));
    let service = service.with_live_requests(log);

    let view = service
        .admin_team_detail(&admin(), &TeamId::new("team-1"), Period::MonthToDate, None)
        .await
        .expect("detail")
        .expect("team exists");
    let ids: Vec<&str> = view
        .usage
        .recent
        .iter()
        .map(|row| row.id.as_str())
        .collect();
    assert!(ids.contains(&"r-1"), "case=member one present");
    assert!(ids.contains(&"r-2"), "case=member two present");
    assert!(!ids.contains(&"r-9"), "case=non-member absent");
}

#[tokio::test]
async fn team_usage_requires_admin() {
    let service = harness();
    seed_team_with_members(service.storage(), "team-1", &[]).await;
    let result = service
        .admin_team_detail(
            &member_identity(),
            &TeamId::new("team-1"),
            Period::MonthToDate,
            None,
        )
        .await;
    assert_eq!(
        result.err(),
        Some(crate::ConsoleError::Forbidden),
        "case=member forbidden"
    );
}
