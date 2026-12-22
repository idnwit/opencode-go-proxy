//! Deterministic tests for the validate path over in-memory storage.

use std::collections::BTreeMap;

use ocp_internal_api::{KeyHash, QuotaVerdict, ValidateRequest, ValidateResponse};
use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, PlaintextToken, Role, TokenName, TokenStatus, UserId,
    hash_token,
};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId, UsageStatus};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPeriod, QuotaPolicy};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{AccountStore, QuotaStore, UsageStore};
use ocp_storage_inmem::InMemoryStorage;

use super::validate;

pub(super) const NOW: u64 = 1_700_100_000; // mid-November 2023 UTC

fn token_plaintext(seed: u8) -> PlaintextToken {
    PlaintextToken::new(format!("ocp_{seed:032x}")).unwrap()
}

pub(super) async fn seed_member_with_token(
    storage: &InMemoryStorage,
    seed: u8,
) -> (UserId, KeyHash) {
    let user = UserId::new(format!("user-{seed}"));
    let member = Member::new(
        user.clone(),
        format!("clerk-{seed}"),
        format!("m{seed}@example.com"),
        format!("Member {seed}"),
        Role::Member,
        true,
        None,
    )
    .unwrap();
    storage.upsert_member(&member).await.unwrap();
    let plaintext = token_plaintext(seed);
    let hash = hash_token(&plaintext);
    let token = DownstreamToken::new(
        DownstreamKeyId::new(format!("key-{seed}")),
        user.clone(),
        TokenName::new("default").unwrap(),
        hash,
        TokenStatus::Active,
        NOW - 100,
        None,
    );
    storage.create_token(&token).await.unwrap();
    (user, KeyHash::from_bytes(*hash.as_bytes()))
}

pub(super) fn finite_policy(dimension: Dimension, limit: u64) -> QuotaPolicy {
    let mut dimensions = BTreeMap::new();
    dimensions.insert(dimension, QuotaBound::Finite(limit));
    QuotaPolicy::from_dimensions(dimensions)
}

fn usage_record(user: &UserId, timestamp_ms: u64, tokens: u64, cost: u64) -> UsageRecord {
    usage_record_model(user, timestamp_ms, tokens, cost, "model-a")
}

fn usage_record_model(
    user: &UserId,
    timestamp_ms: u64,
    tokens: u64,
    cost: u64,
    model: &str,
) -> UsageRecord {
    UsageRecord::from_parts(
        UsageRecordId::new(format!("ur-{timestamp_ms}-{tokens}-{cost}")),
        timestamp_ms,
        Attribution::new(
            user.clone(),
            DownstreamKeyId::new("key-1"),
            KeyId::new("uk-1"),
            SessionId::new("sess"),
        ),
        ProtocolFamily::AnthropicMessages,
        Some(model.to_owned()),
        Some(tokens),
        Some(0),
        None,
        None,
        None,
        Some(cost).filter(|c| *c > 0).map(MicroUsd::new),
        None,
        None,
        UsageStatus::Completed,
        None,
        10,
    )
}

fn month_start_ms() -> u64 {
    QuotaPeriod::containing(NOW).starts_at_unix() * 1_000
}

#[tokio::test]
async fn unknown_hash_yields_unknown_key() {
    let storage = InMemoryStorage::new();
    let request = ValidateRequest::new(KeyHash::from_bytes([0u8; 32]), "muse-large");
    let response = validate(&storage, &request, NOW).await.unwrap();
    assert_eq!(response, ValidateResponse::UnknownKey, "case=unknown");
}

#[tokio::test]
async fn known_enabled_member_without_quota_sources_is_denied() {
    let storage = InMemoryStorage::new();
    let (_, hash) = seed_member_with_token(&storage, 1).await;
    let request = ValidateRequest::new(hash, "muse-large");
    let response = validate(&storage, &request, NOW).await.unwrap();
    let ValidateResponse::Known { enabled, quota, .. } = response else {
        panic!("case=known expected");
    };
    assert!(enabled, "case=enabled");
    let QuotaVerdict::Deny { dimension, .. } = quota else {
        panic!("case=deny expected for sourceless member");
    };
    assert_eq!(dimension, "cost.total", "case=block-dimension");
}

#[tokio::test]
async fn member_within_limits_is_allowed() {
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 2).await;
    storage
        .set_private_policy(&user, Some(finite_policy(Dimension::CostTotal, 1_000)))
        .await
        .unwrap();
    storage
        .append_usage(usage_record(&user, month_start_ms() + 1, 100, 100))
        .await
        .unwrap();
    let request = ValidateRequest::new(hash, "muse-large");
    let response = validate(&storage, &request, NOW).await.unwrap();
    let ValidateResponse::Known { quota, .. } = response else {
        panic!("case=known expected");
    };
    assert_eq!(quota, QuotaVerdict::Allow, "case=within-limits");
    let tokens = storage.list_tokens(&user).await.unwrap();
    assert_eq!(
        tokens[0].last_used_at_unix(),
        Some(NOW),
        "case=active-token-last-used-touched"
    );
}

#[tokio::test]
async fn revoked_token_validation_does_not_count_as_use() {
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 7).await;
    storage
        .revoke_token(&DownstreamKeyId::new("key-7"))
        .await
        .unwrap();
    let response = validate(&storage, &ValidateRequest::new(hash, "muse-large"), NOW)
        .await
        .unwrap();
    let ValidateResponse::Known { enabled, .. } = response else {
        panic!("case=known expected");
    };
    assert!(!enabled, "case=revoked-disabled");
    let tokens = storage.list_tokens(&user).await.unwrap();
    assert_eq!(
        tokens[0].last_used_at_unix(),
        None,
        "case=revoked-not-touched"
    );
}

#[tokio::test]
async fn exhausted_total_dimension_is_denied_with_reset() {
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 3).await;
    storage
        .set_private_policy(&user, Some(finite_policy(Dimension::CostTotal, 100)))
        .await
        .unwrap();
    storage
        .append_usage(usage_record(&user, month_start_ms() + 1, 100, 100))
        .await
        .unwrap();
    let request = ValidateRequest::new(hash, "muse-large");
    let response = validate(&storage, &request, NOW).await.unwrap();
    let ValidateResponse::Known { quota, .. } = response else {
        panic!("case=known expected");
    };
    let QuotaVerdict::Deny {
        dimension,
        resets_at_unix,
    } = quota
    else {
        panic!("case=deny expected, got {quota:?}");
    };
    assert_eq!(dimension, "cost.total", "case=dimension");
    assert_eq!(
        resets_at_unix,
        QuotaPeriod::containing(NOW).resets_at_unix(),
        "case=reset"
    );
}

#[tokio::test]
async fn token_usage_without_cost_never_consumes_quota() {
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 9).await;
    storage
        .set_private_policy(&user, Some(finite_policy(Dimension::CostTotal, 100)))
        .await
        .unwrap();
    storage
        .append_usage(usage_record(&user, month_start_ms() + 1, 1_000_000, 0))
        .await
        .unwrap();
    let request = ValidateRequest::new(hash, "muse-large");
    let response = validate(&storage, &request, NOW).await.unwrap();
    let ValidateResponse::Known { quota, .. } = response else {
        panic!("case=known expected");
    };
    assert_eq!(quota, QuotaVerdict::Allow, "case=tokens-are-statistics");
}

#[tokio::test]
async fn previous_month_usage_does_not_count() {
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 4).await;
    storage
        .set_private_policy(&user, Some(finite_policy(Dimension::CostTotal, 100)))
        .await
        .unwrap();
    storage
        .append_usage(usage_record(&user, month_start_ms() - 60_000, 100, 100))
        .await
        .unwrap();
    let request = ValidateRequest::new(hash, "muse-large");
    let response = validate(&storage, &request, NOW).await.unwrap();
    let ValidateResponse::Known { quota, .. } = response else {
        panic!("case=known expected");
    };
    assert_eq!(quota, QuotaVerdict::Allow, "case=last-month-ignored");
}

#[tokio::test]
async fn disabled_member_validates_as_unknown_key() {
    // The storage contract's hash lookup returns only enabled members, so a
    // disabled member's key validates as unknown — the proxy rejects 401
    // either way, and the response never reveals which part failed.
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 5).await;
    let disabled = Member::new(
        user.clone(),
        "clerk-5".to_owned(),
        "m5@example.com".to_owned(),
        "Member 5".to_owned(),
        Role::Member,
        false,
        None,
    )
    .unwrap();
    storage.upsert_member(&disabled).await.unwrap();
    storage
        .set_private_policy(&user, Some(finite_policy(Dimension::CostTotal, 100)))
        .await
        .unwrap();
    let request = ValidateRequest::new(hash, "muse-large");
    let response = validate(&storage, &request, NOW).await.unwrap();
    assert_eq!(
        response,
        ValidateResponse::UnknownKey,
        "case=disabled-member"
    );
}

#[tokio::test]
async fn per_model_dimension_enforces_only_matching_model() {
    use ocp_kernel_quota::ModelId;
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 6).await;
    let mut dimensions = BTreeMap::new();
    dimensions.insert(
        Dimension::CostModel(ModelId::new("muse-large").unwrap()),
        QuotaBound::Finite(100),
    );
    storage
        .set_private_policy(&user, Some(QuotaPolicy::from_dimensions(dimensions)))
        .await
        .unwrap();
    storage
        .append_usage(usage_record_model(
            &user,
            month_start_ms() + 1,
            100,
            100,
            "muse-large",
        ))
        .await
        .unwrap();
    let response = validate(&storage, &ValidateRequest::new(hash, "muse-large"), NOW)
        .await
        .unwrap();
    let ValidateResponse::Known { quota, .. } = response else {
        panic!("case=known expected");
    };
    let QuotaVerdict::Deny { dimension, .. } = quota else {
        panic!("case=deny expected, got {quota:?}");
    };
    assert_eq!(
        dimension, "cost.models.muse-large",
        "case=per-model-dimension"
    );
    let response = validate(&storage, &ValidateRequest::new(hash, "other-model"), NOW)
        .await
        .unwrap();
    let ValidateResponse::Known { quota, .. } = response else {
        panic!("case=known expected");
    };
    assert_eq!(quota, QuotaVerdict::Allow, "case=other-model-allowed");
}

#[tokio::test]
async fn rollup_usage_enforces_quota_via_query_usage() {
    use ocp_storage_contract::UsageRollupDelta;
    let storage = InMemoryStorage::new();
    let (user, hash) = seed_member_with_token(&storage, 8).await;
    storage
        .set_private_policy(&user, Some(finite_policy(Dimension::CostTotal, 100)))
        .await
        .unwrap();
    // NOW = 1_700_100_000 -> 2023-11-16 UTC.
    let delta = UsageRollupDelta::new(
        "2023-11-16".to_owned(),
        user,
        DownstreamKeyId::new("key-8"),
        Some("muse-large".to_owned()),
        ProtocolFamily::AnthropicMessages,
        1,
        60,
        30,
        0,
        10,
        0,
        100,
        0,
    );
    storage
        .upsert_usage_rollups("batch-q1", &[delta])
        .await
        .unwrap();
    let response = validate(&storage, &ValidateRequest::new(hash, "muse-large"), NOW)
        .await
        .unwrap();
    let ValidateResponse::Known { quota, .. } = response else {
        panic!("case=known expected");
    };
    assert!(
        matches!(quota, QuotaVerdict::Deny { ref dimension, .. } if dimension == "cost.total"),
        "case=rollup-cost-100-of-100-denies, got {quota:?}"
    );
}

#[tokio::test]
async fn trace_enabled_propagates_from_member_or_token() {
    let storage = InMemoryStorage::new();

    // Case 1: neither member nor token has trace_enabled -> false.
    let (user1, hash1) = seed_member_with_token(&storage, 9).await;
    let resp1 = validate(&storage, &ValidateRequest::new(hash1, "muse-large"), NOW)
        .await
        .unwrap();
    assert!(!resp1.trace_enabled(), "case=both-false");

    // Case 2: member has trace_enabled = true -> true.
    storage
        .set_member_trace_enabled(&user1, true)
        .await
        .unwrap();
    let resp2 = validate(&storage, &ValidateRequest::new(hash1, "muse-large"), NOW)
        .await
        .unwrap();
    assert!(resp2.trace_enabled(), "case=member-true");

    // Case 3: token has trace_enabled = true (member false) -> true.
    let (_, hash2) = seed_member_with_token(&storage, 10).await;
    storage
        .set_token_trace_enabled(&DownstreamKeyId::new("key-10"), true)
        .await
        .unwrap();
    let resp3 = validate(&storage, &ValidateRequest::new(hash2, "muse-large"), NOW)
        .await
        .unwrap();
    assert!(resp3.trace_enabled(), "case=token-true");
}
