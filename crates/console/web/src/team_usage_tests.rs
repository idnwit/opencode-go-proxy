//! Team usage screen tests through the wired router: unified anatomy
//! sections, auth guards, empty-team honesty, and the member dashboard
//! polish (cache-read column, model filter bar).

use std::collections::BTreeMap;

use axum::http::StatusCode;
use ocp_kernel_accounts::{DownstreamKeyId, Member, Role, Team, TeamId, TeamMembership, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, UsageObservation};
use ocp_storage_contract::{AccountStore, QuotaStore, UsageStore};
use tower::ServiceExt;

use crate::testsupport::{NOW, VerdictKind, authed, body_string, harness_with_storage};

async fn seed_member(storage: &ocp_storage_inmem::InMemoryStorage, user: &str, name: &str) {
    let member = Member::new(
        UserId::new(user),
        format!("sub-{user}"),
        format!("{user}@example.com"),
        name.to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    storage.upsert_member(&member).await.expect("member store");
}

async fn seed_team(storage: &ocp_storage_inmem::InMemoryStorage, members: &[&str]) {
    let policy = QuotaPolicy::from_dimensions(BTreeMap::from([(
        Dimension::CostTotal,
        QuotaBound::Finite(1_000_000),
    )]));
    let team = Team::new(TeamId::new("team-1"), "engineering".to_owned(), policy, NOW)
        .expect("valid team");
    storage.upsert_team(&team).await.expect("team store");
    for user in members {
        storage
            .upsert_membership(&TeamMembership::new(
                TeamId::new("team-1"),
                UserId::new(*user),
                NOW,
            ))
            .await
            .expect("membership");
    }
}

fn usage_record(id: &str, user: &str, model: &str, cache_read: u64) -> UsageRecord {
    let observation = UsageObservation::new(
        ProtocolFamily::AnthropicMessages,
        Some(model.to_owned()),
        ObservedTokens::new(Some(1_000), Some(200), None, Some(cache_read), None),
        Some(ObservedCost::from_decimal_lexeme("0.012100".to_owned())),
        None,
        None,
    );
    record_from_observation(
        UsageRecordId::new(id),
        &observation,
        Attribution::new(
            UserId::new(user),
            DownstreamKeyId::new("key-1"),
            KeyId::new("uk-1"),
            SessionId::new("sess-1"),
        ),
        RequestTiming::new(NOW * 1_000 - 60_000, Some(120), 1_840),
        UsageStatus::Completed,
    )
    .expect("valid record")
}

#[tokio::test]
async fn team_detail_renders_unified_usage_anatomy() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    seed_member(&storage, "user-2", "Bob").await;
    seed_member(&storage, "user-3", "Cid").await;
    seed_team(&storage, &["user-2", "user-3"]).await;
    storage
        .append_usage(usage_record("r-1", "user-2", "kimi-k3", 300))
        .await
        .expect("usage");
    storage
        .append_usage(usage_record("r-2", "user-3", "glm-5", 0))
        .await
        .expect("usage");

    let response = router
        .oneshot(authed("/admin/teams/team-1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=status");
    let body = body_string(response).await;
    let cases = [
        ("team</span>", "kind badge"),
        ("derived · current members", "honesty label"),
        ("aria-label=\"Period filter\"", "period pills"),
        ("aria-label=\"Filter by model\"", "model filter bar"),
        ("Usage over time", "traffic panel"),
        ("Cache read", "breakdown cache column"),
        ("Members by usage", "ranked members panel"),
        ("Grant used", "grant-used column"),
        ("Recent requests", "recent panel"),
        ("kimi-k3", "model row visible"),
        ("Bob", "member row visible"),
        ("Team quota", "management editor preserved"),
        ("data may lag up to 60 seconds", "freshness note"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}: missing in body");
    }
    // Anatomy order: traffic before breakdown before ranked members.
    let traffic_at = body.find("Usage over time").expect("traffic");
    let breakdown_at = body.find("cache hit share").expect("breakdown");
    let ranked_at = body.find("Members by usage").expect("ranked");
    assert!(
        traffic_at < breakdown_at && breakdown_at < ranked_at,
        "case=anatomy section order"
    );
}

#[tokio::test]
async fn team_detail_empty_team_renders_honest_empty_states() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    seed_team(&storage, &[]).await;
    let response = router
        .oneshot(authed("/admin/teams/team-1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=status");
    let body = body_string(response).await;
    assert!(
        body.contains("No members in this team yet"),
        "case=empty ranked members: {body}"
    );
    assert!(
        body.contains("No usage in the selected period."),
        "case=empty breakdown"
    );
}

#[tokio::test]
async fn team_detail_requires_admin() {
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    seed_team(&storage, &[]).await;
    let response = router
        .oneshot(authed("/admin/teams/team-1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "case=member 403");
}

#[tokio::test]
async fn teams_list_rows_link_to_detail_screen() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    seed_team(&storage, &[]).await;
    let response = router
        .oneshot(authed("/admin/teams"))
        .await
        .expect("response");
    let body = body_string(response).await;
    assert!(
        body.contains("href=\"/admin/teams/team-1\""),
        "case=list row links detail: {body}"
    );
}

#[tokio::test]
async fn team_detail_period_pills_carry_model_filter_forward() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    seed_team(&storage, &[]).await;
    let response = router
        .oneshot(authed("/admin/teams/team-1?period=7d&model=kimi-k3"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=status");
    let body = body_string(response).await;
    assert!(
        body.contains("/admin/teams/team-1?period=24h&amp;model=kimi-k3")
            || body.contains("/admin/teams/team-1?period=24h&model=kimi-k3"),
        "case=period pill preserves model filter: {body}"
    );
}

#[tokio::test]
async fn dashboard_renders_cache_read_column_and_model_filter() {
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    storage
        .append_usage(usage_record("r-1", "user-1", "kimi-k3", 300))
        .await
        .expect("usage");
    let response = router.oneshot(authed("/")).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=status");
    let body = body_string(response).await;
    let cases = [
        ("Cache read", "cache-read column header"),
        ("aria-label=\"Filter by model\"", "model filter bar"),
        ("aria-label=\"Period filter\"", "period pills present"),
        ("kimi-k3", "model row in breakdown"),
        ("Cache-read share", "cache-share KPI card"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}: missing in body");
    }
    // Cache-hit share renders in parentheses next to the cache-read volume:
    // 300 cache read of 1000 input + 300 cache read -> 23%.
    assert!(body.contains("(23%)"), "case=hit share percent: {body}");
}

#[tokio::test]
async fn dashboard_model_filter_narrows_breakdown() {
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    storage
        .append_usage(usage_record("r-1", "user-1", "kimi-k3", 300))
        .await
        .expect("usage");
    storage
        .append_usage(usage_record("r-2", "user-1", "glm-5", 0))
        .await
        .expect("usage");
    let response = router
        .oneshot(authed("/?model=kimi-k3"))
        .await
        .expect("response");
    let body = body_string(response).await;
    let breakdown_at = body.find("cache hit share").expect("breakdown panel");
    let tail = &body[breakdown_at..];
    assert!(tail.contains("kimi-k3"), "case=filtered model present");
    assert!(
        !tail.contains("glm-5"),
        "case=other model filtered out of breakdown"
    );
}

#[tokio::test]
async fn admin_member_detail_mounts_member_usage_anatomy() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    seed_member(&storage, "user-2", "Bob").await;
    storage
        .append_usage(usage_record("r-1", "user-2", "kimi-k3", 300))
        .await
        .expect("usage");
    let response = router
        .oneshot(authed("/admin/members/user-2"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=status");
    let body = body_string(response).await;
    let cases = [
        ("aria-label=\"Period filter\"", "period pills"),
        ("aria-label=\"Filter by model\"", "model filter"),
        ("Usage over time", "traffic panel"),
        ("Cache read", "breakdown cache column"),
        ("Edit private policy", "admin panel preserved"),
        ("Quota sources", "quota composition preserved"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}: missing in body");
    }
}
