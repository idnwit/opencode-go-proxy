//! Page structure tests: key markup of the design system reproduced per page,
//! populated with real store data.

use std::collections::BTreeMap;

use axum::http::{Request, StatusCode};
use ocp_kernel_accounts::{DownstreamKeyId, Member, Role, Team, TeamId, TeamMembership, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_kernel_quota::{Dimension, QuotaBound, QuotaPolicy};
use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, UsageObservation};
use ocp_storage_contract::{AccountStore, QuotaStore, UsageStore};
use tower::ServiceExt;

use crate::testsupport::{
    NOW, VerdictKind, authed, authed_post, body_string, get, harness, harness_with_storage,
};

#[tokio::test]
async fn dashboard_renders_shell_structure_for_member() {
    let router = harness(VerdictKind::Member);
    let response = router.oneshot(authed("/")).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    let cases = [
        ("app-shell", "shell layout"),
        ("class=\"sidebar\"", "sidebar present"),
        ("wordmark", "wordmark"),
        ("nav-item active", "active nav item"),
        ("kpi-row", "kpi row"),
        ("stat-card", "stat cards"),
        ("blocked", "zero-source blocked state"),
        ("no quota sources", "teaching cause per spec"),
        ("chart-wrap", "chart panel"),
        ("<svg viewBox=\"0 0 1160 180\"", "server-rendered svg chart"),
        ("data-table", "recent requests table"),
        ("htmx.org", "htmx from cdn"),
        ("Manage tokens →", "tokens link action"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
    assert!(
        !body.contains("admin/usage"),
        "case=no admin nav for member"
    );
    assert!(body.contains("empty-state"), "case=empty state present");
    assert!(body.contains("No requests yet"), "case=teaching text");
}

#[tokio::test]
async fn tokens_page_lists_store_data() {
    let router = harness(VerdictKind::Member);
    let created = router
        .clone()
        .oneshot(authed_post("/tokens", "name=laptop"))
        .await
        .expect("response");
    assert_eq!(created.status(), StatusCode::OK, "case=creation succeeds");
    let reveal = body_string(created).await;
    let reveal_cases = [
        ("Token created", "reveal modal"),
        ("shown once", "reveal warning"),
        ("ocp_", "plaintext in reveal"),
        ("data-copy", "copy action"),
        ("modal-warning", "warning style"),
    ];
    for (needle, case) in reveal_cases {
        assert!(reveal.contains(needle), "case={case}");
    }

    let response = router.oneshot(authed("/tokens")).await.expect("response");
    let body = body_string(response).await;
    let cases = [
        ("<h1>Tokens</h1>", "title"),
        ("laptop", "token name row"),
        ("ocp_…", "masked prefix"),
        ("pill pill-ok", "active pill"),
        ("hx-delete=\"/tokens/", "revoke action"),
        ("<th>Prefix</th>", "prefix column"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
    let excerpt = reveal_token_excerpt(&reveal);
    assert!(!body.contains(&excerpt), "case=plaintext never in list");
}

fn reveal_token_excerpt(reveal: &str) -> String {
    let start = reveal.find("<code>ocp_").map(|i| i + 6).unwrap_or(0);
    reveal[start..start + 20.min(reveal.len() - start)].to_owned()
}

#[tokio::test]
async fn token_revocation_roundtrip() {
    let router = harness(VerdictKind::Member);
    router
        .clone()
        .oneshot(authed_post("/tokens", "name=ci-bot"))
        .await
        .expect("response");
    let list = router
        .clone()
        .oneshot(authed("/tokens"))
        .await
        .expect("response");
    let body = body_string(list).await;
    let id_start = body.find("hx-delete=\"/tokens/").expect("revoke link") + 19;
    let id_end = body[id_start..].find('"').expect("id end") + id_start;
    let id = body[id_start..id_end].to_owned();
    let revoke = Request::builder()
        .method("DELETE")
        .uri(format!("/tokens/{id}"))
        .header("cookie", "__session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.clone().oneshot(revoke).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=revoke succeeds");
    let list = router.oneshot(authed("/tokens")).await.expect("response");
    let body = body_string(list).await;
    assert!(body.contains("pill pill-dim"), "case=revoked pill");
    assert!(body.contains("dimmed"), "case=dimmed row");
}

#[tokio::test]
async fn requests_page_renders_rows_and_histogram() {
    let router = harness(VerdictKind::Member);
    let response = router.oneshot(authed("/requests")).await.expect("response");
    let body = body_string(response).await;
    let cases = [
        ("<h1>Requests</h1>", "title"),
        ("filter-bar", "filter bar"),
        ("select-filter", "filters"),
        ("Loaded requests per minute", "honest histogram label"),
        ("data-table", "table"),
        ("filters persist in URL", "url persistence note"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
}

#[tokio::test]
async fn admin_usage_renders_fleet_structure() {
    let router = harness(VerdictKind::Admin);
    let response = router
        .clone()
        .oneshot(authed("/admin/usage"))
        .await
        .expect("response");
    let body = body_string(response).await;
    let cases = [
        ("<h1>Fleet usage</h1>", "fleet title"),
        ("kpi-row", "kpi row"),
        ("rank-grid", "rankings"),
        ("Top members", "member ranking"),
        ("By model", "model ranking"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
    let teams = router
        .oneshot(authed("/admin/teams"))
        .await
        .expect("response");
    let body = body_string(teams).await;
    assert!(body.contains("<h1>Teams</h1>"), "case=teams title");
    assert!(body.contains("Create team"), "case=create action");
    assert!(
        body.contains("nothing is shared"),
        "case=team semantics note"
    );
}

#[tokio::test]
async fn admin_member_detail_renders_quota_editor() {
    let router = harness(VerdictKind::Admin);
    let response = router
        .oneshot(authed("/admin/members/user-1"))
        .await
        .expect("response");
    let body = body_string(response).await;
    let cases = [
        ("back-link", "back link"),
        ("Quota sources", "sources panel"),
        ("Edit private policy", "policy editor"),
        ("Effective limit = private + face value", "composition note"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
}

#[tokio::test]
async fn quota_edit_flow_updates_policy() {
    let router = harness(VerdictKind::Admin);
    let response = router
        .oneshot(authed_post(
            "/admin/members/user-1/quota",
            "tokens_total=2000000&cost_total_dollars=50",
        ))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case=quota edit renders detail"
    );
    let body = body_string(response).await;
    assert!(body.contains("2M"), "case=new limit visible");
}

#[tokio::test]
async fn team_creation_flow() {
    let router = harness(VerdictKind::Admin);
    let response = router
        .oneshot(authed_post(
            "/admin/teams",
            "name=engineering&tokens_total=12000000",
        ))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "case=redirect to teams"
    );
}

#[tokio::test]
async fn request_filters_carry_names_and_values() {
    let router = harness(VerdictKind::Member);
    router
        .clone()
        .oneshot(authed_post("/tokens", "name=laptop"))
        .await
        .expect("create token");
    let response = router
        .oneshot(authed(
            "/requests?status=200&model=kimi-k3&from=2024-02-01&to=2024-02-15",
        ))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    let cases = [
        (r#"name="token""#, "token select named"),
        (r#"name="model""#, "model select named"),
        (r#"name="status""#, "status select named"),
        (r#"name="from""#, "from date input named"),
        (r#"name="to""#, "to date input named"),
        (r#"value="ocpkey_"#, "token option value is the key id"),
        (r#"value="200" selected"#, "status selection reflected"),
        (r#"value="kimi-k3" selected"#, "model selection reflected"),
        (r#"value="2024-02-01""#, "from date reflected"),
        (r#"value="2024-02-15""#, "to date reflected"),
        (">laptop</option>", "token option label is the name"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
}

#[tokio::test]
async fn admin_token_revocation_roundtrip() {
    let router = harness(VerdictKind::Admin);
    // The admin's own tokens are revocable through the admin drill-down of
    // their own member id, exercising the same path cross-member revocation
    // uses.
    let created = router
        .clone()
        .oneshot(authed_post("/tokens", "name=ci-bot"))
        .await
        .expect("create");
    assert_eq!(created.status(), StatusCode::OK, "case=admin self token");
    let detail = router
        .clone()
        .oneshot(authed("/admin/members/admin-1"))
        .await
        .expect("detail");
    let body = body_string(detail).await;
    assert!(body.contains("ci-bot"), "case=token listed in drill-down");
    let marker = "hx-delete=\"/admin/members/admin-1/tokens/";
    let start = body.find(marker).expect("revoke action") + marker.len();
    let end = body[start..].find('"').expect("id end") + start;
    let token_id = body[start..end].to_owned();
    let revoke = Request::builder()
        .method("DELETE")
        .uri(format!("/admin/members/admin-1/tokens/{token_id}"))
        .header("cookie", "__session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.clone().oneshot(revoke).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=revoke renders");
    let body = body_string(response).await;
    assert!(body.contains("pill pill-dim"), "case=revoked pill shown");
}

#[tokio::test]
async fn member_cannot_reach_admin_token_revocation() {
    let router = harness(VerdictKind::Member);
    let request = Request::builder()
        .method("DELETE")
        .uri("/admin/members/user-1/tokens/ocpkey_fake")
        .header("cookie", "__session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "case=member 403");
}

#[tokio::test]
async fn duplicate_team_name_conflicts() {
    let router = harness(VerdictKind::Admin);
    let first = router
        .clone()
        .oneshot(authed_post("/admin/teams", "name=eng"))
        .await
        .expect("first");
    assert_eq!(first.status(), StatusCode::SEE_OTHER, "case=first created");
    let second = router
        .oneshot(authed_post("/admin/teams", "name=eng"))
        .await
        .expect("second");
    assert_eq!(second.status(), StatusCode::CONFLICT, "case=duplicate 409");
}

fn usage_record(id: &str, user: &str, model: &str) -> UsageRecord {
    let observation = UsageObservation::new(
        ProtocolFamily::AnthropicMessages,
        Some(model.to_owned()),
        ObservedTokens::new(Some(1_000), Some(200), None, None, None),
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

async fn seed_member(
    storage: &ocp_storage_inmem::InMemoryStorage,
    user: &str,
    display_name: &str,
    email: &str,
) {
    let member = Member::new(
        UserId::new(user),
        format!("sub-{user}"),
        email.to_owned(),
        display_name.to_owned(),
        Role::Member,
        true,
        None,
    )
    .expect("valid member");
    storage.upsert_member(&member).await.expect("member store");
}

async fn seed_team(storage: &ocp_storage_inmem::InMemoryStorage) {
    let policy = QuotaPolicy::from_dimensions(BTreeMap::from([(
        Dimension::TokensTotal,
        QuotaBound::Finite(12_000_000),
    )]));
    let team = Team::new(
        TeamId::new("team-1"),
        "<script>alert(1)</script>".to_owned(),
        policy,
        NOW,
    )
    .expect("valid team");
    storage.upsert_team(&team).await.expect("team store");
    seed_member(
        storage,
        "user-2",
        "<script>alert(2)</script>",
        "evil<x>@example.com",
    )
    .await;
    let membership = TeamMembership::new(TeamId::new("team-1"), UserId::new("user-2"), NOW);
    storage
        .upsert_membership(&membership)
        .await
        .expect("membership store");
}

#[tokio::test]
async fn full_document_starts_with_lowercase_doctype() {
    let member = harness(VerdictKind::Member);
    let response = member.oneshot(authed("/")).await.expect("response");
    let body = body_string(response).await;
    assert!(
        body.starts_with("<!doctype html>\n"),
        "case=full page doctype: {body}"
    );
    let admin = harness(VerdictKind::Admin);
    let response = admin
        .oneshot(authed("/admin/members"))
        .await
        .expect("response");
    let body = body_string(response).await;
    assert!(
        body.starts_with("<!doctype html>\n"),
        "case=admin doctype: {body}"
    );
}

#[tokio::test]
async fn request_drawer_escapes_model_and_strips_hydration_markers() {
    let (router, storage) = harness_with_storage(VerdictKind::Member);
    let hostile = "</dd><script>alert(1)</script>";
    storage
        .append_usage(usage_record("req-drawer-1", "user-1", hostile))
        .await
        .expect("usage store");
    let response = router
        .oneshot(authed("/requests/req-drawer-1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=drawer status");
    let body = body_string(response).await;
    assert_no_hydration_artifacts(&body, "/requests/req-drawer-1");
    assert!(body.contains("detail-drawer"), "case=drawer markup: {body}");
    assert!(body.contains("Request detail"), "case=drawer title");
    assert!(
        !body.contains("<script>alert(1)</script>"),
        "case=no raw script: {body}"
    );
    assert!(
        body.contains("&lt;/dd&gt;&lt;script&gt;alert(1)&lt;/script&gt;"),
        "case=escaped model: {body}"
    );
}

#[tokio::test]
async fn team_detail_and_create_form_escape_and_strip_hydration_markers() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin);
    seed_team(&storage).await;
    for path in ["/admin/teams/new", "/admin/teams/team-1", "/admin/teams"] {
        let response = router
            .clone()
            .oneshot(authed(path))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK, "case={path} status");
        assert_no_hydration_artifacts(&body_string(response).await, path);
    }
    let detail = body_string(
        router
            .oneshot(authed("/admin/teams/team-1"))
            .await
            .expect("response"),
    )
    .await;
    assert!(
        !detail.contains("<script>alert"),
        "case=no raw script in detail: {detail}"
    );
    assert!(
        detail.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "case=team name escaped: {detail}"
    );
    assert!(
        detail.contains("&lt;script&gt;alert(2)&lt;/script&gt;"),
        "case=member name escaped: {detail}"
    );
    assert!(
        detail.contains("evil&lt;x&gt;@example.com"),
        "case=email escaped: {detail}"
    );
}

async fn authed_get_body(router: &axum::Router, path: &str) -> String {
    action_body(router, authed(path)).await
}

async fn action_body(router: &axum::Router, request: Request<axum::body::Body>) -> String {
    let response = router.clone().oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=request status");
    body_string(response).await
}

#[tokio::test]
async fn admin_member_pages_and_fleet_escape_and_strip_markers() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin);
    seed_member(
        &storage,
        "user-2",
        "<script>alert(2)</script>",
        "evil<x>@example.com",
    )
    .await;
    storage
        .append_usage(usage_record(
            "req-fleet-1",
            "<script>alert(4)</script>",
            "kimi-k3",
        ))
        .await
        .expect("usage store");
    for path in ["/admin/members", "/admin/members/user-2", "/admin/usage"] {
        let body = authed_get_body(&router, path).await;
        assert_no_hydration_artifacts(&body, path);
    }
    let list = authed_get_body(&router, "/admin/members").await;
    assert!(
        !list.contains("<script>alert(2)</script>"),
        "case=no raw script in list: {list}"
    );
    assert!(
        list.contains("&lt;script&gt;alert(2)&lt;/script&gt;"),
        "case=member name escaped in list: {list}"
    );
    let detail = authed_get_body(&router, "/admin/members/user-2").await;
    assert!(
        detail.contains("evil&lt;x&gt;@example.com"),
        "case=email escaped in detail: {detail}"
    );
    let fleet = authed_get_body(&router, "/admin/usage").await;
    assert!(
        !fleet.contains("<script>alert(4)</script>"),
        "case=no raw script in fleet: {fleet}"
    );
    assert!(
        fleet.contains("&lt;script&gt;alert(4)&lt;/script&gt;"),
        "case=fleet user id escaped: {fleet}"
    );
}

#[tokio::test]
async fn admin_quota_edit_renders_bare_main_fragment() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin);
    seed_member(&storage, "user-2", "User Two", "user2@example.com").await;
    let quota_edit = Request::builder()
        .method("POST")
        .uri("/admin/members/user-2/quota")
        .header("cookie", "__session=fake-test-token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("hx-request", "true")
        .body(axum::body::Body::from(
            "tokens_total=2000000&cost_total_dollars=50",
        ))
        .expect("request");
    let body = action_body(&router, quota_edit).await;
    assert_no_hydration_artifacts(&body, "quota action");
    assert!(body.contains("2M"), "case=quota edit updated: {body}");
    assert!(
        body.contains("<main class=\"content\">"),
        "case=bare main fragment: {body}"
    );
}

#[tokio::test]
async fn admin_token_revoke_renders_escaped_fragment() {
    let (router, _) = harness_with_storage(VerdictKind::Admin);
    let created = router
        .clone()
        .oneshot(authed_post(
            "/tokens",
            "name=%3Cscript%3Ealert(3)%3C%2Fscript%3E",
        ))
        .await
        .expect("create token");
    assert_eq!(created.status(), StatusCode::OK, "case=token created");
    let detail = authed_get_body(&router, "/admin/members/admin-1").await;
    assert_no_hydration_artifacts(&detail, "admin member detail");
    let token_id = first_revoke_token_id(&detail);
    let revoke = Request::builder()
        .method("DELETE")
        .uri(format!("/admin/members/admin-1/tokens/{token_id}"))
        .header("cookie", "__session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request");
    let body = action_body(&router, revoke).await;
    assert_no_hydration_artifacts(&body, "revoke action");
    assert!(body.contains("pill pill-dim"), "case=revoked pill");
    assert!(
        body.contains("&lt;script&gt;alert(3)&lt;/script&gt;"),
        "case=token name escaped: {body}"
    );
    assert!(
        !body.contains("<script>alert(3)</script>"),
        "case=no raw token script: {body}"
    );
}

fn first_revoke_token_id(detail: &str) -> String {
    let marker = "hx-delete=\"/admin/members/admin-1/tokens/";
    let start = detail.find(marker).expect("revoke action") + marker.len();
    let end = detail[start..].find('"').expect("id end") + start;
    detail[start..end].to_owned()
}

fn assert_no_hydration_artifacts(body: &str, case: &str) {
    for marker in ["data-hk", "<!--t-->", "<!--/-->", "<!-->"] {
        assert!(!body.contains(marker), "case={case} marker={marker}");
    }
}

#[tokio::test]
async fn rendered_pages_and_fragments_carry_no_hydration_markers() {
    let member = harness(VerdictKind::Member);
    for path in ["/", "/tokens", "/requests", "/tokens/new"] {
        let response = member
            .clone()
            .oneshot(authed(path))
            .await
            .expect("response");
        assert_eq!(response.status(), StatusCode::OK, "case={path} status");
        assert_no_hydration_artifacts(&body_string(response).await, path);
    }
    let sign_in = member
        .clone()
        .oneshot(get("/sign-in"))
        .await
        .expect("response");
    assert_no_hydration_artifacts(&body_string(sign_in).await, "/sign-in");
    let forbidden = member
        .clone()
        .oneshot(authed("/admin/usage"))
        .await
        .expect("response");
    assert_eq!(
        forbidden.status(),
        StatusCode::FORBIDDEN,
        "case=forbidden 403"
    );
    assert_no_hydration_artifacts(&body_string(forbidden).await, "forbidden");
    let fragment = Request::builder()
        .uri("/")
        .header("cookie", "__session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = member.oneshot(fragment).await.expect("response");
    assert_no_hydration_artifacts(&body_string(response).await, "hx fragment");
    let admin = harness(VerdictKind::Admin);
    for path in [
        "/admin/usage",
        "/admin/members",
        "/admin/members/admin-1",
        "/admin/teams",
        "/admin/teams/new",
    ] {
        let response = admin.clone().oneshot(authed(path)).await.expect("response");
        assert_eq!(response.status(), StatusCode::OK, "case={path} status");
        assert_no_hydration_artifacts(&body_string(response).await, path);
    }
}

#[tokio::test]
async fn user_data_is_escaped_in_page_text_and_attributes() {
    let router = harness(VerdictKind::Member);
    let created = router
        .clone()
        .oneshot(authed_post(
            "/tokens",
            "name=%22%3E%3Cscript%3Ealert(1)%3C%2Fscript%3E%26x",
        ))
        .await
        .expect("create");
    assert_eq!(created.status(), StatusCode::OK, "case=token created");
    let response = router.oneshot(authed("/tokens")).await.expect("response");
    let body = body_string(response).await;
    assert!(
        !body.contains("<script>alert(1)</script>"),
        "case=no raw script tag"
    );
    assert!(
        body.contains("&lt;script&gt;alert(1)&lt;/script&gt;&amp;x"),
        "case=text escaped: {body}"
    );
    assert!(
        body.contains(
            "Revoke &quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt;&amp;x? New requests reject immediately."
        ),
        "case=attribute escaped: {body}"
    );
}

#[tokio::test]
async fn token_creation_modal_uses_valueless_close_marker() {
    let router = harness(VerdictKind::Member);
    let response = router
        .oneshot(authed("/tokens/new"))
        .await
        .expect("response");
    let body = body_string(response).await;
    assert!(
        body.contains(" data-close-dialog>"),
        "case=bare marker: {body}"
    );
    assert!(
        !body.contains("data-close-dialog="),
        "case=no marker value: {body}"
    );
    assert!(body.contains(" open>"), "case=bare open attr: {body}");
}
