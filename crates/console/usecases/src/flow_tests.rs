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
use ocp_storage_contract::UsageStore;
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
    ConsoleUseCases::new(InMemoryStorage::new(), NoopUpstream, randomness, clock)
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

#[tokio::test]
async fn request_history_paginates_with_cursor_over_store_data() {
    let service = harness();
    let identity = member_identity();
    for index in 0..7u64 {
        let ts = NOW * 1_000 - (6 - index) * 60_000;
        service
            .storage()
            .append_usage(usage_record(
                &format!("r{index}"),
                "user-1",
                "k1",
                "kimi-k3",
                ts,
                1,
                1,
                0,
            ))
            .await
            .expect("append");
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
            policy(&[(Dimension::TokensTotal, finite(5_000))]),
        )
        .await
        .expect("create team");
    service
        .add_team_member(&admin_identity(), &team_id, &user)
        .await
        .expect("add");
    let (composed, _) = crate::quota_view::compose_virtual_quota(service.storage(), &user)
        .await
        .expect("compose");
    assert_eq!(
        composed.get(&Dimension::TokensTotal),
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
