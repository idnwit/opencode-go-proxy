//! Derivation, ownership, and empty-state tests for the token usage assembly.

use std::sync::{Arc, Mutex};

use ocp_kernel_accounts::{DownstreamKeyId, Member, Role, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageStatus;
use ocp_metrics_engine::{IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{AccountStore, TimeSeriesStore, UsageRollupDelta, UsageStore};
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

fn member() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "sess-1".to_owned())
}

fn admin() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("admin-1"), Role::Admin, "sess-2".to_owned())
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

fn live_entry(id: &str, user: &str, key: &str, model: &str) -> LiveRequest {
    LiveRequest {
        id: id.to_owned(),
        timestamp_unix_ms: NOW * 1_000 - 60_000,
        user_id: UserId::new(user),
        downstream_key_id: DownstreamKeyId::new(key),
        upstream_key_id: KeyId::new("uk-1"),
        session_id: "ses-1".to_owned(),
        provider: "opencode-go".to_owned(),
        protocol: ProtocolFamily::AnthropicMessages,
        model: Some(model.to_owned()),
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

fn ts_point(user: &str, key: &str, model: &str, ts: u64, count: u64) -> IngestPoint {
    let labels = LabelSet::new(vec![
        Label::new("user_id", user).expect("label"),
        Label::new("downstream_key_id", key).expect("label"),
        Label::new("model", model).expect("label"),
        Label::new("status", "completed").expect("label"),
    ])
    .expect("set");
    IngestPoint {
        series: SeriesKey::new(
            MetricName::new("ocp_requests_total").expect("metric"),
            labels,
        ),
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

fn rollup(user: &str, key: &str, input: u64, output: u64, cache_read: u64) -> UsageRollupDelta {
    UsageRollupDelta::new(
        "2024-02-15".to_owned(),
        UserId::new(user),
        DownstreamKeyId::new(key),
        Some("kimi-k3".to_owned()),
        ProtocolFamily::AnthropicMessages,
        3,
        input,
        output,
        0,
        cache_read,
        0,
        50_000,
        0,
    )
    .with_first_byte_ms_sum(300)
    .with_first_byte_count(3)
    .with_gen_ms_sum(2_000)
    .with_gen_output_tokens(80)
}

async fn mint(
    service: &ConsoleUseCases<InMemoryStorage, NoopUpstream>,
    name: &str,
) -> DownstreamKeyId {
    service
        .create_token(&member(), TokenName::new(name).expect("name"))
        .await
        .expect("create")
        .metadata()
        .id()
        .clone()
}

#[tokio::test]
async fn derives_kpis_share_traffic_and_recent() {
    let service = harness();
    let token = mint(&service, "laptop").await;
    let other = mint(&service, "ci-bot").await;
    service
        .storage()
        .upsert_usage_rollups(
            "b-rollups",
            &[
                rollup("user-1", token.as_str(), 1_000, 200, 600),
                rollup("user-1", other.as_str(), 3_000, 600, 0),
            ],
        )
        .await
        .expect("rollups");
    let key = token.as_str();
    seed_batch(
        service.storage(),
        "b-ts",
        &[
            ts_point("user-1", key, "kimi-k3", NOW - 3 * 3_600, 4),
            ts_point("user-1", key, "glm-5", NOW - 5 * 60, 2),
            ts_point("user-1", other.as_str(), "kimi-k3", NOW - 3 * 3_600, 9),
        ],
    )
    .await;
    let log = Arc::new(FakeLiveLog(Mutex::new(vec![
        live_entry("r-token", "user-1", key, "kimi-k3"),
        live_entry("r-other", "user-1", other.as_str(), "kimi-k3"),
    ])));
    let service = service.with_live_requests(log);

    let view = service
        .token_usage(&member(), &token, Period::Hours24, None)
        .await
        .expect("view");

    assert_eq!(view.token_name, "laptop", "case=name");
    assert_eq!(view.owner_label, "you", "case=self owner label");
    assert_eq!(view.totals.requests, 3, "case=rollup requests");
    assert_eq!(view.totals.input_tokens, 1_000, "case=input");
    assert_eq!(view.totals.output_tokens, 200, "case=output");
    assert_eq!(view.totals.cost_micro_usd, 50_000, "case=cost");
    assert_eq!(view.totals.avg_ttft_ms, Some(100), "case=ttft");
    assert_eq!(view.totals.cache_hit_percent, Some(37), "case=cache share");
    // key tokens 1000+200+600=1800 of owner total 1800+3600=5400 -> 33%
    assert_eq!(view.share_of_owner_percent, Some(33), "case=owner share");

    // Traffic merges both compaction tiers: the 3h-old point compacted
    // into the 30m tier and the 5m-old point still in the minute tier.
    assert_eq!(view.traffic.bucket_secs, 1_800, "case=24h resolves 30m");
    assert_eq!(
        view.traffic.labels,
        vec!["kimi-k3".to_owned(), "glm-5".to_owned()],
        "case=ranked model labels"
    );
    let kimi_total: f64 = view.traffic.series[0].iter().flatten().sum();
    let glm_total: f64 = view.traffic.series[1].iter().flatten().sum();
    assert_eq!(kimi_total, 4.0, "case=kimi requests across tiers");
    assert_eq!(glm_total, 2.0, "case=glm requests across tiers");
    assert_eq!(
        view.models_available,
        vec!["kimi-k3".to_owned(), "glm-5".to_owned()],
        "case=model catalog"
    );
    assert_eq!(view.breakdown.len(), 2, "case=breakdown rows");
    assert_eq!(view.breakdown[0].model, "kimi-k3", "case=first row");
    assert_eq!(view.breakdown[0].requests, 4, "case=row requests");
    assert_eq!(view.breakdown[0].share_percent, 66, "case=row share");

    assert_eq!(view.recent.len(), 1, "case=only this token's live rows");
    assert_eq!(view.recent[0].id, "r-token", "case=live row id");
    assert_eq!(
        view.recent[0].token_name.as_deref(),
        Some("laptop"),
        "case=joined name"
    );
}

#[tokio::test]
async fn member_cannot_read_foreign_token() {
    let service = harness();
    let token = mint(&service, "laptop").await;
    let stranger = ConsoleIdentity::new(UserId::new("user-2"), Role::Member, "s".to_owned());
    let outcome = service
        .token_usage(&stranger, &token, Period::Hours24, None)
        .await;
    assert_eq!(
        outcome.err(),
        Some(crate::ConsoleError::NotFound),
        "case=foreign token hidden as not-found"
    );
}

#[tokio::test]
async fn unknown_token_is_not_found() {
    let service = harness();
    let outcome = service
        .token_usage(
            &member(),
            &DownstreamKeyId::new("ocpkey_missing"),
            Period::Hours24,
            None,
        )
        .await;
    assert_eq!(
        outcome.err(),
        Some(crate::ConsoleError::NotFound),
        "case=unknown token"
    );
}

#[tokio::test]
async fn admin_reads_other_members_token_with_owner_label() {
    let service = harness();
    provision(service.storage(), "user-1").await;
    provision(service.storage(), "admin-1").await;
    let token = mint(&service, "laptop").await;
    let view = service
        .token_usage(&admin(), &token, Period::Hours24, None)
        .await
        .expect("admin view");
    assert_eq!(view.owner_label, "user-1", "case=owner named for admin");
}

#[tokio::test]
async fn zero_usage_renders_honest_empty_view() {
    let service = harness();
    let token = mint(&service, "laptop").await;
    let view = service
        .token_usage(&member(), &token, Period::MonthToDate, None)
        .await
        .expect("view");
    assert_eq!(view.totals.requests, 0, "case=no requests");
    assert_eq!(view.share_of_owner_percent, None, "case=no share base");
    assert!(view.traffic.timestamps.is_empty(), "case=no traffic");
    assert!(view.breakdown.is_empty(), "case=no breakdown");
    assert!(view.recent.is_empty(), "case=no recent");
    assert!(view.active, "case=token active");
}

#[tokio::test]
async fn model_filter_narrows_traffic_and_breakdown_not_kpis() {
    let service = harness();
    let token = mint(&service, "laptop").await;
    service
        .storage()
        .upsert_usage_rollups("b-r", &[rollup("user-1", token.as_str(), 100, 50, 0)])
        .await
        .expect("rollups");
    let key = token.as_str();
    seed_batch(
        service.storage(),
        "b-ts",
        &[
            ts_point("user-1", key, "kimi-k3", NOW - 3 * 3_600, 4),
            ts_point("user-1", key, "glm-5", NOW - 3 * 3_600, 2),
        ],
    )
    .await;
    let view = service
        .token_usage(&member(), &token, Period::Hours24, Some("glm-5".to_owned()))
        .await
        .expect("view");
    assert_eq!(
        view.traffic.labels,
        vec!["glm-5".to_owned()],
        "case=chart narrowed"
    );
    assert_eq!(view.breakdown.len(), 1, "case=breakdown narrowed");
    assert_eq!(view.breakdown[0].model, "glm-5", "case=breakdown model");
    assert_eq!(view.totals.input_tokens, 100, "case=kpi unfiltered");
    assert_eq!(
        view.models_available,
        vec!["kimi-k3".to_owned(), "glm-5".to_owned()],
        "case=catalog keeps every model"
    );
}
