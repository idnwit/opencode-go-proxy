//! Quota and usage integration tests over the real in-memory storage.

use std::collections::BTreeMap;

use ocp_kernel_accounts::{DownstreamKeyId, Team, TeamId, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_kernel_quota::{Dimension, ModelId, QuotaBound, QuotaPolicy};
use ocp_pipeline_core::{ObservedTokens, ProtocolFamily, UsageObservation};
use ocp_storage_contract::{UsageGroup, UsageStore};

use crate::error::AdminError;
use crate::testsupport::{FEB_2024_START_MS, FIXED_NOW_SECS, JAN_2024_START_MS, block_on, service};

fn owner() -> UserId {
    UserId::new("user-alice")
}

fn finite_tokens_total(amount: u64) -> QuotaPolicy {
    let mut dimensions = BTreeMap::new();
    dimensions.insert(Dimension::TokensTotal, QuotaBound::Finite(amount));
    QuotaPolicy::from_dimensions(dimensions)
}

fn record(
    id: &str,
    user: &str,
    timestamp_ms: u64,
    model: &str,
    input: u64,
    output: u64,
) -> ocp_kernel_metering::UsageRecord {
    let observation = UsageObservation::new(
        ProtocolFamily::OpenAiChatCompletions,
        Some(model.to_owned()),
        ObservedTokens::new(Some(input), Some(output), None, None, None),
        None,
        None,
        Some(input + output),
    );
    let attribution = Attribution::new(
        UserId::new(user),
        DownstreamKeyId::new(format!("key-{user}")),
        KeyId::new("upstream"),
        ocp_kernel_keypool::SessionId::new("session"),
    );
    record_from_observation(
        UsageRecordId::new(id),
        &observation,
        attribution,
        RequestTiming::new(timestamp_ms, Some(1), 2),
        UsageStatus::Completed,
    )
    .expect("fixture record is valid")
}

#[test]
fn private_policy_set_get_roundtrip() {
    let service = service();
    assert!(
        block_on(service.private_policy(&owner()))
            .expect("read")
            .is_none(),
        "no policy initially"
    );
    block_on(service.set_private_policy(&owner(), Some(finite_tokens_total(1_000)))).expect("set");
    let policy = block_on(service.private_policy(&owner()))
        .expect("read")
        .expect("policy present");
    assert_eq!(
        policy.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(1_000))
    );
    block_on(service.set_private_policy(&owner(), None)).expect("clear");
    assert!(
        block_on(service.private_policy(&owner()))
            .expect("read")
            .is_none(),
        "cleared policy reads as none"
    );
}

#[test]
fn effective_quota_matches_independent_recomputation() {
    let service = service();
    let private = finite_tokens_total(1_000);
    block_on(service.set_private_policy(&owner(), Some(private))).expect("set private");

    let team_a = block_on(service.create_team("alpha".to_owned(), finite_tokens_total(2_000)))
        .expect("create team a");
    let team_b = block_on(service.create_team("beta".to_owned(), finite_tokens_total(4_000)))
        .expect("create team b");
    block_on(service.add_team_member(&team_a, &owner())).expect("join a");
    block_on(service.add_team_member(&team_b, &owner())).expect("join b");

    let quota = block_on(service.effective_quota(&owner())).expect("compose");
    // Independent oracle: plain arithmetic over the face values, never the
    // composition function under test.
    let expected = 1_000 + 2_000 + 4_000;
    assert_eq!(
        quota.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(expected)),
        "virtual quota must equal private plus team face values"
    );
    assert_eq!(quota.source_count(), 3);

    block_on(service.remove_team_member(&team_b, &owner())).expect("leave b");
    let quota = block_on(service.effective_quota(&owner())).expect("compose");
    assert_eq!(
        quota.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(1_000 + 2_000)),
        "removal stops allocation immediately"
    );
}

#[test]
fn team_policy_edit_applies_to_all_members_at_once() {
    let service = service();
    let team_id = block_on(service.create_team("alpha".to_owned(), finite_tokens_total(2_000)))
        .expect("create team");
    block_on(service.add_team_member(&team_id, &owner())).expect("join");
    let before = block_on(service.effective_quota(&owner())).expect("compose");
    assert_eq!(
        before.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(2_000))
    );

    // Editing replaces the team policy; effective limits move at once.
    let edited = Team::new(
        TeamId::new(team_id.as_str()),
        "alpha".to_owned(),
        finite_tokens_total(9_000),
        FIXED_NOW_SECS,
    )
    .expect("valid team");
    block_on(service.upsert_team(&edited)).expect("edit");
    let after = block_on(service.effective_quota(&owner())).expect("compose");
    assert_eq!(
        after.get(&Dimension::TokensTotal),
        Some(QuotaBound::Finite(9_000)),
        "edited policy applies without membership changes"
    );
}

#[test]
fn unlimited_in_any_source_makes_dimension_unlimited() {
    let service = service();
    let mut dimensions = BTreeMap::new();
    dimensions.insert(Dimension::TokensTotal, QuotaBound::Unlimited);
    block_on(service.set_private_policy(&owner(), Some(QuotaPolicy::from_dimensions(dimensions))))
        .expect("set private unlimited");
    let team_id = block_on(service.create_team("alpha".to_owned(), finite_tokens_total(2_000)))
        .expect("create team");
    block_on(service.add_team_member(&team_id, &owner())).expect("join");
    let quota = block_on(service.effective_quota(&owner())).expect("compose");
    assert_eq!(
        quota.get(&Dimension::TokensTotal),
        Some(QuotaBound::Unlimited),
        "one unlimited source makes the dimension unlimited"
    );
}

#[test]
fn member_with_zero_sources_has_no_quota_sources() {
    let service = service();
    let quota = block_on(service.effective_quota(&owner())).expect("compose");
    assert!(
        !quota.has_sources(),
        "zero-source members are fully blocked per spec"
    );
}

#[test]
fn remove_unknown_membership_is_not_found() {
    let service = service();
    let error = block_on(service.remove_team_member(&TeamId::new("missing"), &owner()))
        .expect_err("unknown membership must fail");
    assert_eq!(error, AdminError::NotFound("team membership"));
}

#[test]
fn usage_fleet_query_covers_every_member() {
    let service = service();
    let t = JAN_2024_START_MS + 1_000;
    block_on(
        service
            .storage()
            .append_usage(record("r1", "alice", t, "m1", 10, 5)),
    )
    .expect("append");
    block_on(
        service
            .storage()
            .append_usage(record("r2", "bob", t, "m1", 20, 10)),
    )
    .expect("append");
    let rows =
        block_on(service.usage(None, JAN_2024_START_MS, FEB_2024_START_MS, UsageGroup::User))
            .expect("query");
    assert_eq!(rows.len(), 2, "fleet query covers both members");
    let alice = rows
        .iter()
        .find(|row| row.group() == "alice")
        .expect("alice row");
    assert_eq!(alice.input_tokens(), 10);
    assert_eq!(alice.output_tokens(), 5);
    assert_eq!(alice.allowance(), 15, "allowance sums at face value");
}

#[test]
fn usage_member_query_filters_to_one_member() {
    let service = service();
    let t = JAN_2024_START_MS + 1_000;
    block_on(
        service
            .storage()
            .append_usage(record("r1", "alice", t, "m1", 10, 5)),
    )
    .expect("append");
    block_on(
        service
            .storage()
            .append_usage(record("r2", "bob", t, "m1", 20, 10)),
    )
    .expect("append");
    let rows = block_on(service.usage(
        Some(UserId::new("alice")),
        JAN_2024_START_MS,
        FEB_2024_START_MS,
        UsageGroup::User,
    ))
    .expect("query");
    assert_eq!(rows.len(), 1, "member query isolates one member");
    assert_eq!(rows[0].group(), "alice");
}

#[test]
fn usage_query_window_excludes_out_of_range_records() {
    let service = service();
    block_on(service.storage().append_usage(record(
        "before",
        "alice",
        JAN_2024_START_MS - 1,
        "m1",
        10,
        5,
    )))
    .expect("append");
    block_on(service.storage().append_usage(record(
        "inside",
        "alice",
        JAN_2024_START_MS + 1,
        "m1",
        10,
        5,
    )))
    .expect("append");
    block_on(service.storage().append_usage(record(
        "after",
        "alice",
        FEB_2024_START_MS,
        "m1",
        10,
        5,
    )))
    .expect("append");
    let rows = block_on(service.usage(None, JAN_2024_START_MS, FEB_2024_START_MS, UsageGroup::Day))
        .expect("query");
    let total: u64 = rows.iter().map(|row| row.requests()).sum();
    assert_eq!(total, 1, "window is [from, to) in milliseconds");
}

#[test]
fn usage_rejects_inverted_window() {
    let service = service();
    let result =
        block_on(service.usage(None, FEB_2024_START_MS, JAN_2024_START_MS, UsageGroup::User));
    assert!(
        matches!(result, Err(AdminError::InvalidInput(_))),
        "case=window"
    );
}

#[test]
fn current_month_window_is_the_containing_utc_month() {
    let service = service();
    let (from, to) = service.current_month_window_ms();
    assert_eq!(from, JAN_2024_START_MS, "fixed clock sits in January 2024");
    assert_eq!(to, FEB_2024_START_MS);
}

#[test]
fn per_model_dimension_keys_compose_exact_model_ids() {
    let service = service();
    let model = ModelId::new("kimi-k2").expect("valid model id");
    let mut dimensions = BTreeMap::new();
    dimensions.insert(
        Dimension::TokensModel(model.clone()),
        QuotaBound::Finite(500),
    );
    block_on(service.set_private_policy(&owner(), Some(QuotaPolicy::from_dimensions(dimensions))))
        .expect("set");
    let quota = block_on(service.effective_quota(&owner())).expect("compose");
    assert_eq!(
        quota.get(&Dimension::TokensModel(model)),
        Some(QuotaBound::Finite(500))
    );
}
