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
    NOW, VerdictKind, authed, authed_post, body_string, get, harness, harness_dev,
    harness_with_live, harness_with_storage,
};

fn htmx_post(path: &str, form: &str) -> Request<axum::body::Body> {
    Request::builder()
        .method("POST")
        .uri(path)
        .header("cookie", "session=fake-test-token")
        .header("hx-request", "true")
        .header("content-type", "application/x-www-form-urlencoded")
        .body(axum::body::Body::from(form.to_owned()))
        .expect("request")
}

fn htmx_get(path: &str) -> Request<axum::body::Body> {
    Request::builder()
        .uri(path)
        .header("cookie", "session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request")
}

fn htmx_delete(path: &str) -> Request<axum::body::Body> {
    Request::builder()
        .method("DELETE")
        .uri(path)
        .header("cookie", "session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request")
}

#[tokio::test]
async fn how_to_use_renders_guide_with_placeholder_edge() {
    let router = harness(VerdictKind::Member).await;
    let response = router
        .oneshot(authed("/how-to-use"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    assert!(
        body.contains("<main class=\"fe-main\">"),
        "case=content wrapped in main column"
    );
    let cases = [
        ("How to use", "page title"),
        (
            "fe-nav__item\" href=\"/how-to-use\" aria-current=\"page\"",
            "active nav item",
        ),
        ("Get a token", "token section"),
        ("/anthropic/v1/messages", "anthropic path"),
        ("/openai/v1/responses", "responses path"),
        ("/openai/v1/chat/completions", "chat completions path"),
        ("/openai/v1/models", "catalog path"),
        ("ANTHROPIC_BASE_URL", "claude code config"),
        ("wire_api", "codex config"),
        (
            "@opencode/ai/providers/openai-compatible",
            "opencode config",
        ),
        ("~/.pi/agent/models.json", "pi config"),
        ("~/.hermes/config.yaml", "hermes config"),
        ("CLAUDE_CODE_MAX_CONTEXT_TOKENS", "claude context window"),
        ("CLAUDE_CODE_AUTO_MODE_SERVER=0", "auto mode fallback"),
        ("CLAUDE_CODE_AUTO_MODE_MODEL", "auto mode classifier alias"),
        ("safeguard_results", "auto mode server check"),
        ("February 16, 2027", "auto mode fallback deadline"),
        ("model must be a configured alias", "troubleshooting"),
        ("x-opencode-session", "session header"),
        ("&lt;edge-url&gt;", "placeholder present when unconfigured"),
        ("does not know where the proxy edge", "placeholder note"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
}

#[tokio::test]
async fn dashboard_renders_shell_structure_for_member() {
    let router = harness(VerdictKind::Member).await;
    let response = router.oneshot(authed("/")).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    let cases = [
        ("fe-app", "shell layout"),
        ("class=\"fe-nav\"", "sidebar present"),
        ("fe-nav__brand", "wordmark"),
        (
            "fe-nav__item\" href=\"/\" aria-current=\"page\"",
            "active nav item",
        ),
        ("fe-stats", "kpi row"),
        ("fe-stat", "stat cards"),
        ("blocked", "zero-source blocked state"),
        ("no quota sources", "teaching cause per spec"),
        (
            "No quota sources — requests reject until an admin assigns your quota.",
            "zero-source banner names missing sources",
        ),
        ("fe-panel", "chart panel"),
        ("<svg viewBox=\"0 0 1160 180\"", "server-rendered svg chart"),
        ("fe-table", "recent requests table"),
        ("/static/htmx.min.js", "htmx vendored"),
        ("Manage tokens →", "tokens link action"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
    assert!(
        !body.contains("admin/usage"),
        "case=no admin nav for member"
    );
    assert!(
        !body.contains("Quota exhausted"),
        "case=zero-source banner never claims month exhaustion"
    );
    assert!(body.contains("fe-empty"), "case=empty state present");
    assert!(body.contains("No requests yet"), "case=teaching text");
}

#[tokio::test]
async fn dashboard_quota_banner_reports_exhaustion_at_finite_limit() {
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    storage
        .set_private_policy(
            &UserId::new("user-1"),
            Some(QuotaPolicy::from_dimensions(
                [(Dimension::CostTotal, QuotaBound::Finite(100))].into(),
            )),
        )
        .await
        .expect("private policy");
    storage
        .append_usage(usage_record("req-exhausted", "user-1", "kimi-k3"))
        .await
        .expect("usage record");
    let response = router.oneshot(authed("/")).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=dashboard renders");
    let body = body_string(response).await;
    assert!(
        body.contains(
            "Quota exhausted — requests reject until the month resets. Ask an admin to raise your allocation."
        ),
        "case=exhausted banner remains for finite-limit exhaustion"
    );
    assert!(
        !body.contains("No quota sources"),
        "case=exhausted banner does not claim missing sources"
    );
}

#[tokio::test]
async fn tokens_page_lists_store_data() {
    let router = harness(VerdictKind::Member).await;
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
        ("fe-alert fe-alert--warn", "warning style"),
    ];
    for (needle, case) in reveal_cases {
        assert!(reveal.contains(needle), "case={case}");
    }

    let response = router.oneshot(authed("/tokens")).await.expect("response");
    let body = body_string(response).await;
    let cases = [
        ("<h1 class=\"fe-pagehead__title\">Tokens</h1>", "title"),
        ("laptop", "token name row"),
        ("ocp_…", "masked prefix"),
        ("fe-badge fe-badge--ok", "active pill"),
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
    let router = harness(VerdictKind::Member).await;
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
        .header("cookie", "session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.clone().oneshot(revoke).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=revoke succeeds");
    let list = router.oneshot(authed("/tokens")).await.expect("response");
    let body = body_string(list).await;
    assert!(body.contains("fe-badge"), "case=revoked pill");
    assert!(body.contains("fe-muted"), "case=dimmed row");
}

#[tokio::test]
async fn token_regeneration_roundtrip_opens_reveal_modal_and_refreshes_table() {
    let router = harness(VerdictKind::Member).await;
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
    let id_end = body.find("/regenerate\"").expect("id end");
    let id_start = body[..id_end].rfind("/tokens/").expect("regen link") + 8;
    let id = body[id_start..id_end].to_owned();

    let response = router
        .clone()
        .oneshot(htmx_post(&format!("/tokens/{id}/regenerate"), ""))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case=regenerate succeeds"
    );
    let regen_body = body_string(response).await;
    assert_no_hydration_artifacts(&regen_body, "token regenerate response");
    assert!(
        regen_body.contains("token-created-title"),
        "case=reveal modal returned: {regen_body}"
    );
    assert!(
        regen_body.contains("hx-swap-oob=\"outerHTML\""),
        "case=oob table refresh returned"
    );
    assert!(
        regen_body.contains("1 active · 2 total"),
        "case=old token revoked and new token active in refreshed panel: {regen_body}"
    );
    assert!(
        regen_body.contains("revoked"),
        "case=old token shows revoked"
    );

    let conflict = router
        .oneshot(htmx_post(&format!("/tokens/{id}/regenerate"), ""))
        .await
        .expect("response");
    assert_eq!(
        conflict.status(),
        StatusCode::CONFLICT,
        "case=regenerating already-revoked token conflicts"
    );
}

#[tokio::test]
async fn requests_page_renders_rows_and_histogram() {
    let router = harness(VerdictKind::Member).await;
    let response = router.oneshot(authed("/requests")).await.expect("response");
    let body = body_string(response).await;
    let cases = [
        ("<h1 class=\"fe-pagehead__title\">Requests</h1>", "title"),
        ("fe-filterbar", "filter bar"),
        ("fe-select", "filters"),
        ("Loaded requests per minute", "honest histogram label"),
        ("fe-table", "table"),
        ("filters persist in URL", "url persistence note"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}");
    }
}

#[tokio::test]
async fn admin_usage_renders_fleet_structure() {
    let router = harness(VerdictKind::Admin).await;
    let response = router
        .clone()
        .oneshot(authed("/admin/usage"))
        .await
        .expect("response");
    let body = body_string(response).await;
    let cases = [
        (
            "<h1 class=\"fe-pagehead__title\">Fleet usage</h1>",
            "fleet title",
        ),
        ("fe-stats", "kpi row"),
        ("fe-grid fe-grid--2", "rankings"),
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
    assert!(
        body.contains("<h1 class=\"fe-pagehead__title\">Teams</h1>"),
        "case=teams title"
    );
    assert!(body.contains("Create team"), "case=create action");
    assert!(
        body.contains("nothing is shared"),
        "case=team semantics note"
    );
}

#[tokio::test]
async fn admin_member_detail_renders_quota_editor() {
    let router = harness(VerdictKind::Admin).await;
    let response = router
        .oneshot(authed("/admin/members/user-1"))
        .await
        .expect("response");
    let body = body_string(response).await;
    let cases = [
        ("fe-pagehead__crumb", "back link"),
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
    let router = harness(VerdictKind::Admin).await;
    let response = router
        .oneshot(authed_post(
            "/admin/members/user-1/quota",
            "cost_total_dollars=50",
        ))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case=quota edit renders detail"
    );
    let body = body_string(response).await;
    assert!(body.contains("$50"), "case=new limit visible");
}

#[tokio::test]
async fn team_creation_flow() {
    let router = harness(VerdictKind::Admin).await;
    let response = router
        .oneshot(authed_post(
            "/admin/teams",
            "name=engineering&cost_total_dollars=12",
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
    let router = harness(VerdictKind::Member).await;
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
    let router = harness(VerdictKind::Admin).await;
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
        .header("cookie", "session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.clone().oneshot(revoke).await.expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=revoke renders");
    let body = body_string(response).await;
    assert!(body.contains("fe-badge"), "case=revoked pill shown");
}

#[tokio::test]
async fn member_cannot_reach_admin_token_revocation() {
    let router = harness(VerdictKind::Member).await;
    let request = Request::builder()
        .method("DELETE")
        .uri("/admin/members/user-1/tokens/ocpkey_fake")
        .header("cookie", "session=fake-test-token")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = router.oneshot(request).await.expect("response");
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "case=member 403");
}

#[tokio::test]
async fn duplicate_team_name_conflicts() {
    let router = harness(VerdictKind::Admin).await;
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
        Dimension::CostTotal,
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
    let member = harness(VerdictKind::Member).await;
    let response = member.oneshot(authed("/")).await.expect("response");
    let body = body_string(response).await;
    assert!(
        body.starts_with("<!doctype html>\n"),
        "case=full page doctype: {body}"
    );
    let admin = harness(VerdictKind::Admin).await;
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

pub(crate) fn live_request(id: &str, user: &str, model: &str) -> ocp_console_usecases::LiveRequest {
    ocp_console_usecases::LiveRequest {
        id: id.to_owned(),
        timestamp_unix_ms: NOW * 1_000,
        user_id: UserId::new(user),
        downstream_key_id: DownstreamKeyId::new("k-1"),
        upstream_key_id: KeyId::new("uk-1"),
        session_id: "sess-1".to_owned(),
        provider: "opencode-go".to_owned(),
        protocol: ProtocolFamily::OpenAiResponses,
        model: Some(model.to_owned()),
        input_tokens: Some(1_000),
        output_tokens: Some(250),
        reasoning_tokens: Some(40),
        cache_read_tokens: Some(200),
        cache_write_tokens: Some(50),
        cost_micro_usd: Some(4_200),
        billing_source: Some("subscription".to_owned()),
        allowance: None,
        status: UsageStatus::Completed,
        first_byte_ms: Some(120),
        total_ms: 1_120,
        request_body: None,
        response_body: None,
    }
}

#[tokio::test]
async fn request_drawer_escapes_model_and_strips_hydration_markers() {
    let (router, _storage, live) = harness_with_live(VerdictKind::Member).await;
    let hostile = "</dd><script>alert(1)</script>";
    live.0
        .lock()
        .expect("live lock")
        .push(live_request("req-drawer-1", "user-1", hostile));
    let response = router
        .oneshot(authed("/requests/req-drawer-1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=drawer status");
    let body = body_string(response).await;
    assert_no_hydration_artifacts(&body, "/requests/req-drawer-1");
    assert!(body.contains("fe-drawer"), "case=drawer markup: {body}");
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
async fn admin_request_drawer_opens_member_request() {
    let (router, _storage, live) = harness_with_live(VerdictKind::Admin).await;
    live.0
        .lock()
        .expect("live lock")
        .push(live_request("req-member-1", "user-1", "kimi-k3"));
    let response = router
        .oneshot(authed("/requests/req-member-1"))
        .await
        .expect("response");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "case=admin drawer status"
    );
    let body = body_string(response).await;
    assert!(
        body.contains("fe-drawer"),
        "case=admin drawer markup: {body}"
    );
    assert!(body.contains("Request detail"), "case=admin drawer title");
}

#[tokio::test]
async fn team_detail_and_create_form_escape_and_strip_hydration_markers() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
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
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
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
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    seed_member(&storage, "user-2", "User Two", "user2@example.com").await;
    let quota_edit = Request::builder()
        .method("POST")
        .uri("/admin/members/user-2/quota")
        .header("cookie", "session=fake-test-token")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("hx-request", "true")
        .body(axum::body::Body::from("cost_total_dollars=50"))
        .expect("request");
    let body = action_body(&router, quota_edit).await;
    assert_no_hydration_artifacts(&body, "quota action");
    assert!(body.contains("$50"), "case=quota edit updated: {body}");
    assert!(
        body.contains("<main class=\"fe-main\">"),
        "case=bare main fragment: {body}"
    );
}

#[tokio::test]
async fn admin_token_revoke_renders_escaped_fragment() {
    let (router, _) = harness_with_storage(VerdictKind::Admin).await;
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
        .header("cookie", "session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request");
    let body = action_body(&router, revoke).await;
    assert_no_hydration_artifacts(&body, "revoke action");
    assert!(body.contains("fe-badge"), "case=revoked pill");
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
    let member = harness(VerdictKind::Member).await;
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
        .header("cookie", "session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request");
    let response = member.oneshot(fragment).await.expect("response");
    assert_no_hydration_artifacts(&body_string(response).await, "hx fragment");
    let admin = harness(VerdictKind::Admin).await;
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
    let router = harness(VerdictKind::Member).await;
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
    let router = harness(VerdictKind::Member).await;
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

#[tokio::test]
async fn htmx_main_navigation_swaps_outer_main_and_team_create_uses_redirect() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let response = router
        .clone()
        .oneshot(htmx_get("/admin/teams"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=htmx page ok");
    assert_eq!(
        response
            .headers()
            .get("hx-reswap")
            .and_then(|value| value.to_str().ok()),
        Some("outerHTML"),
        "case=main fragment swaps outerHTML"
    );
    let body = body_string(response).await;
    assert!(
        body.starts_with(r#"<main class="fe-main">"#),
        "case=bare main fragment: {body}"
    );
    assert!(!body.contains("<!doctype"), "case=no shell in fragment");

    let created = router
        .clone()
        .oneshot(htmx_post(
            "/admin/teams",
            "name=design&cost_total_dollars=50",
        ))
        .await
        .expect("create");
    assert_eq!(created.status(), StatusCode::OK, "case=htmx create ok");
    assert_eq!(
        created
            .headers()
            .get("hx-redirect")
            .and_then(|value| value.to_str().ok()),
        Some("/admin/teams"),
        "case=htmx create performs full navigation"
    );

    let teams = storage.list_teams().await.expect("teams");
    assert_eq!(teams.len(), 1, "case=team persisted");
    assert_eq!(teams[0].name(), "design", "case=name stored");
    assert_eq!(
        teams[0].policy().get(&Dimension::CostTotal),
        Some(QuotaBound::Finite(50_000_000)),
        "case=cost cap stored in micro-USD"
    );

    let list = router
        .clone()
        .oneshot(htmx_get("/admin/teams"))
        .await
        .expect("list");
    let list = body_string(list).await;
    assert!(list.contains("design"), "case=team row present: {list}");
    assert!(
        list.contains("cost $50"),
        "case=allocation uses dollar units: {list}"
    );
}

#[tokio::test]
async fn team_create_errors_stay_inline_for_htmx_and_preserve_entered_values() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let invalid = router
        .clone()
        .oneshot(htmx_post("/admin/teams", "name=eng&cost_total_dollars=abc"))
        .await
        .expect("invalid");
    assert_eq!(
        invalid.status(),
        StatusCode::OK,
        "case=htmx error swaps visible inline fragment"
    );
    let body = body_string(invalid).await;
    assert!(
        body.contains(r#"role="alert""#),
        "case=inline alert: {body}"
    );
    assert!(
        body.contains("Cost cap must be a dollar amount"),
        "case=message shown: {body}"
    );
    assert!(
        body.contains(r#"value="eng""#) && body.contains(r#"value="abc""#),
        "case=entered values preserved: {body}"
    );
    assert!(storage.list_teams().await.expect("teams").is_empty());

    let direct = router
        .clone()
        .oneshot(authed_post(
            "/admin/teams",
            "name=eng&cost_total_dollars=-5",
        ))
        .await
        .expect("direct");
    assert_eq!(
        direct.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "case=plain form failure status"
    );
    let body = body_string(direct).await;
    assert!(
        body.contains("fe-auth") && body.contains("Team not created"),
        "case=styled standalone error document: {body}"
    );

    let created = router
        .clone()
        .oneshot(htmx_post("/admin/teams", "name=eng"))
        .await
        .expect("create");
    assert_eq!(created.status(), StatusCode::OK, "case=create");
    let duplicate = router
        .clone()
        .oneshot(htmx_post("/admin/teams", "name=eng"))
        .await
        .expect("duplicate");
    assert_eq!(duplicate.status(), StatusCode::OK, "case=duplicate inline");
    let body = body_string(duplicate).await;
    assert!(
        body.contains("A team with this name already exists"),
        "case=conflict explained inline: {body}"
    );
}

#[tokio::test]
async fn team_detail_edits_policy_renames_uses_member_picker_and_deletes() {
    let kimi = ocp_kernel_quota::ModelId::new("kimi-k3").expect("model id");
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let policy = QuotaPolicy::from_dimensions(BTreeMap::from([
        (Dimension::CostTotal, QuotaBound::Finite(50_000_000)),
        (
            Dimension::CostModel(kimi.clone()),
            QuotaBound::Finite(1_000_000),
        ),
    ]));
    let team =
        Team::new(TeamId::new("team-1"), "engineering".to_owned(), policy, NOW).expect("team");
    storage.upsert_team(&team).await.expect("seed team");
    seed_member(&storage, "user-1", "Alice", "alice@example.com").await;
    seed_member(&storage, "user-2", "Bob", "bob@example.com").await;
    let membership = TeamMembership::new(TeamId::new("team-1"), UserId::new("user-1"), NOW);
    storage
        .upsert_membership(&membership)
        .await
        .expect("membership");

    let response = router
        .clone()
        .oneshot(authed("/admin/teams/team-1"))
        .await
        .expect("detail");
    assert_eq!(response.status(), StatusCode::OK, "case=detail ok");
    let body = body_string(response).await;
    for (needle, case) in [
        (r#"id="team-edit-name""#, "editable team name"),
        (r#"value="engineering""#, "name prefilled"),
        (r#"id="team-edit-cost""#, "cost field"),
        (r#"value="50""#, "cost prefilled in dollars"),
        (
            r##"hx-target="#team-members-panel""##,
            "member removal refreshes panel",
        ),
        (r#"name="user_id""#, "member picker posts user id"),
        ("Bob — bob@example.com", "candidate shown by name and email"),
        (r#"value="user-2""#, "candidate value is user id"),
    ] {
        assert!(body.contains(needle), "case={case}: {body}");
    }
    assert!(
        !body.contains("tokens_total"),
        "case=no token quota input: {body}"
    );
    assert!(
        !body.contains(r#"<option value="user-1""#),
        "case=current member excluded from picker: {body}"
    );

    let invalid = router
        .clone()
        .oneshot(htmx_post(
            "/admin/teams/team-1",
            "name=platform&cost_total_dollars=x",
        ))
        .await
        .expect("invalid update");
    assert_eq!(invalid.status(), StatusCode::OK, "case=inline error ok");
    assert_eq!(
        invalid
            .headers()
            .get("hx-reswap")
            .and_then(|value| value.to_str().ok()),
        Some("outerHTML"),
        "case=detail main swapped"
    );
    let body = body_string(invalid).await;
    assert!(
        body.contains("Cost cap must be a dollar amount"),
        "case=error surfaced: {body}"
    );
    assert!(
        body.contains(r#"value="platform""#) && body.contains(r#"value="x""#),
        "case=submitted edit values preserved: {body}"
    );
    let unchanged = storage
        .find_team(&TeamId::new("team-1"))
        .await
        .expect("find")
        .expect("team");
    assert_eq!(unchanged.name(), "engineering", "case=invalid not saved");

    let saved = router
        .clone()
        .oneshot(htmx_post(
            "/admin/teams/team-1",
            "name=platform&cost_total_dollars=75&tokens_total=",
        ))
        .await
        .expect("save");
    assert_eq!(saved.status(), StatusCode::OK, "case=save ok");
    let body = body_string(saved).await;
    assert!(body.contains("Team quota saved."), "case=notice: {body}");
    assert!(body.contains("platform"), "case=new name: {body}");
    assert!(body.contains(r#"value="75""#), "case=new cost: {body}");
    let updated = storage
        .find_team(&TeamId::new("team-1"))
        .await
        .expect("find")
        .expect("team");
    assert_eq!(updated.name(), "platform", "case=renamed");
    assert_eq!(
        updated.policy().get(&Dimension::CostTotal),
        Some(QuotaBound::Finite(75_000_000)),
        "case=cost updated"
    );
    assert_eq!(
        updated.policy().get(&Dimension::CostModel(kimi)),
        None,
        "case=dimension absent from the form removed"
    );

    let blank_add = router
        .clone()
        .oneshot(htmx_post("/admin/teams/team-1/members", "user_id="))
        .await
        .expect("blank add");
    assert_eq!(blank_add.status(), StatusCode::OK, "case=blank inline");
    assert!(
        body_string(blank_add)
            .await
            .contains("Choose a member from the roster"),
        "case=blank member validation"
    );

    let unknown_add = router
        .clone()
        .oneshot(htmx_post("/admin/teams/team-1/members", "user_id=ghost"))
        .await
        .expect("unknown add");
    assert_eq!(unknown_add.status(), StatusCode::OK, "case=unknown inline");
    assert!(
        body_string(unknown_add)
            .await
            .contains("not in the roster yet"),
        "case=unknown member validation"
    );

    let added = router
        .clone()
        .oneshot(htmx_post("/admin/teams/team-1/members", "user_id=user-2"))
        .await
        .expect("add");
    assert_eq!(added.status(), StatusCode::OK, "case=add ok");
    assert_eq!(
        added
            .headers()
            .get("hx-redirect")
            .and_then(|value| value.to_str().ok()),
        Some("/admin/teams/team-1"),
        "case=add refreshes detail page"
    );

    let removed = router
        .clone()
        .oneshot(htmx_delete("/admin/teams/team-1/members/user-2"))
        .await
        .expect("remove");
    assert_eq!(removed.status(), StatusCode::OK, "case=remove ok");
    let body = body_string(removed).await;
    assert!(
        body.contains(r#"id="team-members-panel""#) && body.contains("Alice"),
        "case=refreshed panel keeps remaining member: {body}"
    );
    assert!(
        !body.contains("Bob"),
        "case=removed member gone from panel: {body}"
    );

    let removed_last = router
        .clone()
        .oneshot(htmx_delete("/admin/teams/team-1/members/user-1"))
        .await
        .expect("remove last");
    let body = body_string(removed_last).await;
    assert!(
        body.contains("No members yet — add a member from the roster below."),
        "case=empty state appears after last removal: {body}"
    );

    let deleted = router
        .clone()
        .oneshot(htmx_post("/admin/teams/team-1/delete", ""))
        .await
        .expect("delete");
    assert_eq!(deleted.status(), StatusCode::OK, "case=delete ok");
    assert_eq!(
        deleted
            .headers()
            .get("hx-redirect")
            .and_then(|value| value.to_str().ok()),
        Some("/admin/teams"),
        "case=delete redirects to teams"
    );
    assert!(
        storage
            .find_team(&TeamId::new("team-1"))
            .await
            .expect("find")
            .is_none(),
        "case=team removed"
    );
}

#[tokio::test]
async fn member_quota_editor_prefills_cost_and_keeps_inline_errors_and_history() {
    let kimi = ocp_kernel_quota::ModelId::new("kimi-k3").expect("model id");
    let (router, storage, live) = harness_with_live(VerdictKind::Admin).await;
    let user = UserId::new("user-1");
    storage
        .set_private_policy(
            &user,
            Some(QuotaPolicy::from_dimensions(BTreeMap::from([
                (Dimension::CostTotal, QuotaBound::Finite(50_000_000)),
                (
                    Dimension::CostModel(kimi.clone()),
                    QuotaBound::Finite(2_000_000),
                ),
            ]))),
        )
        .await
        .expect("seed policy");
    live.0
        .lock()
        .expect("live lock")
        .push(live_request("r1", "user-1", "kimi-k3"));

    let page = router
        .clone()
        .oneshot(authed("/admin/members/user-1"))
        .await
        .expect("detail");
    let body = body_string(page).await;
    for (needle, case) in [
        (r#"id="cost-total""#, "cost field"),
        (r#"value="50""#, "cost prefilled"),
        ("$50", "cost cap summary in dollars"),
        ("kimi-k3", "request history shown"),
    ] {
        assert!(body.contains(needle), "case={case}: {body}");
    }

    let invalid = router
        .clone()
        .oneshot(htmx_post(
            "/admin/members/user-1/quota",
            "cost_total_dollars=abc",
        ))
        .await
        .expect("invalid");
    assert_eq!(invalid.status(), StatusCode::OK, "case=inline error ok");
    assert_eq!(
        invalid
            .headers()
            .get("hx-reswap")
            .and_then(|value| value.to_str().ok()),
        Some("outerHTML"),
        "case=detail main swapped"
    );
    let body = body_string(invalid).await;
    assert!(
        body.contains("Cost cap must be a dollar amount") && body.contains(r#"value="abc""#),
        "case=error and entry preserved: {body}"
    );
    assert!(
        body.contains("kimi-k3"),
        "case=request history survives rejected edit: {body}"
    );

    let direct = router
        .clone()
        .oneshot(authed_post(
            "/admin/members/user-1/quota",
            "cost_total_dollars=abc",
        ))
        .await
        .expect("direct invalid");
    assert_eq!(
        direct.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "case=plain form status"
    );
    let body = body_string(direct).await;
    assert!(
        body.contains("fe-auth") && body.contains("Quota not saved"),
        "case=styled standalone error: {body}"
    );

    let saved = router
        .clone()
        .oneshot(htmx_post(
            "/admin/members/user-1/quota",
            "cost_total_dollars=75&tokens_total=",
        ))
        .await
        .expect("save");
    assert_eq!(saved.status(), StatusCode::OK, "case=save ok");
    let body = body_string(saved).await;
    assert!(
        body.contains("Private quota saved."),
        "case=success notice: {body}"
    );
    assert!(body.contains("$75"), "case=updated cost shown: {body}");
    assert!(
        body.contains("kimi-k3"),
        "case=request history survives saved edit: {body}"
    );
    let stored = storage
        .private_policy(&user)
        .await
        .expect("read")
        .expect("policy");
    assert_eq!(
        stored.get(&Dimension::CostTotal),
        Some(QuotaBound::Finite(75_000_000)),
        "case=cost saved"
    );
    assert_eq!(
        stored.get(&Dimension::CostModel(kimi)),
        None,
        "case=dimension absent from the form removed"
    );
}

#[tokio::test]
async fn token_creation_htmx_refreshes_table_and_revoke_swaps_row() {
    let router = harness(VerdictKind::Member).await;
    let created = router
        .clone()
        .oneshot(htmx_post("/tokens", "name=laptop"))
        .await
        .expect("create");
    assert_eq!(created.status(), StatusCode::OK, "case=create ok");
    let body = body_string(created).await;
    assert!(
        body.contains("Token created") && body.contains("ocpkey_"),
        "case=one-time reveal shown: {body}"
    );
    assert!(
        body.contains(r#"hx-swap-oob="outerHTML""#) && body.contains("laptop"),
        "case=token table refreshed out of band: {body}"
    );

    let duplicate = router
        .clone()
        .oneshot(htmx_post("/tokens", "name=laptop"))
        .await
        .expect("duplicate");
    assert_eq!(
        duplicate.status(),
        StatusCode::OK,
        "case=duplicate error swaps inline"
    );
    let body = body_string(duplicate).await;
    assert!(
        body.contains(r#"role="alert""#)
            && body.contains("already used")
            && body.contains(r#"value="laptop""#),
        "case=inline error and name preserved: {body}"
    );

    let direct = router
        .clone()
        .oneshot(authed_post("/tokens", "name="))
        .await
        .expect("direct invalid");
    assert_eq!(
        direct.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "case=plain form failure"
    );
    let body = body_string(direct).await;
    assert!(
        body.contains("fe-auth") && body.contains("Token not created"),
        "case=styled error document: {body}"
    );

    let page = router
        .clone()
        .oneshot(authed("/tokens"))
        .await
        .expect("page");
    let body = body_string(page).await;
    let marker = r#"hx-delete="/tokens/"#;
    let start = body.find(marker).expect("revoke action") + marker.len();
    let end = body[start..].find('"').expect("id end") + start;
    let token_id = body[start..end].to_owned();
    let revoked = router
        .clone()
        .oneshot(htmx_delete(&format!("/tokens/{token_id}")))
        .await
        .expect("revoke");
    assert_eq!(revoked.status(), StatusCode::OK, "case=revoke ok");
    let body = body_string(revoked).await;
    assert!(
        body.starts_with(r#"<tr class="fe-muted">"#) && body.contains("revoked"),
        "case=updated row swapped into table: {body}"
    );
    assert!(
        !body.contains(marker),
        "case=revoked row no longer offers revoke: {body}"
    );
}

#[tokio::test]
async fn requests_filters_keep_canonical_url_clear_action_and_empty_copy() {
    let router = harness(VerdictKind::Member).await;
    let unfiltered = router
        .clone()
        .oneshot(authed("/requests"))
        .await
        .expect("unfiltered");
    let body = body_string(unfiltered).await;
    assert!(
        body.contains("No requests yet — requests appear after your agent calls the proxy."),
        "case=unfiltered teaching copy: {body}"
    );
    assert!(
        !body.contains("Clear filters"),
        "case=no clear action when unfiltered"
    );
    assert!(
        body.contains(r#"id="request-drawer""#),
        "case=drawer container exists: {body}"
    );

    let filtered = router
        .clone()
        .oneshot(authed("/requests?status=200"))
        .await
        .expect("filtered");
    let body = body_string(filtered).await;
    assert!(
        body.contains("No requests match these filters."),
        "case=filtered empty copy: {body}"
    );
    assert!(
        body.contains("Clear filters") && body.contains(r#"href="/requests""#),
        "case=clear filters link: {body}"
    );
    assert!(
        body.contains(r#"class="fe-label-text""#),
        "case=visible filter labels: {body}"
    );

    let htmx = router
        .clone()
        .oneshot(htmx_get("/requests?status=200&model=&token=&from=&to="))
        .await
        .expect("htmx filtered");
    assert_eq!(htmx.status(), StatusCode::OK, "case=htmx ok");
    assert_eq!(
        htmx.headers()
            .get("hx-push-url")
            .and_then(|value| value.to_str().ok()),
        Some("/requests?status=200"),
        "case=canonical URL omits empty params"
    );
    assert_eq!(
        htmx.headers()
            .get("hx-reswap")
            .and_then(|value| value.to_str().ok()),
        Some("outerHTML"),
        "case=main outer swap"
    );
}

#[tokio::test]
async fn shell_sign_out_is_post_form_and_dev_sign_in_links_to_console() {
    let router = harness(VerdictKind::Member).await;
    let response = router.oneshot(authed("/")).await.expect("page");
    let body = body_string(response).await;
    assert!(
        body.contains(r#"action="/logout""#) && body.contains(r#"method="post""#),
        "case=sign out is a real form post: {body}"
    );
    assert!(
        body.contains("fe-btn fe-btn--ghost fe-btn--sm") && body.contains("Sign out"),
        "case=sign out button present: {body}"
    );
    assert!(
        !body.contains(r#"hx-post="/logout""#),
        "case=sign out does not use htmx swapping"
    );

    let dev = harness_dev(VerdictKind::Member)
        .await
        .oneshot(get("/sign-in"))
        .await
        .expect("sign in dev");
    assert_eq!(dev.status(), StatusCode::OK, "case=dev sign-in ok");
    let body = body_string(dev).await;
    assert!(
        body.contains("Dev auth is enabled")
            && body.contains(r#"href="/""#)
            && body.contains("Open console"),
        "case=dev splash points back to console: {body}"
    );
    assert!(
        body.contains("/static/components.css"),
        "case=dev splash uses console stylesheet: {body}"
    );

    let clerk = harness(VerdictKind::Member)
        .await
        .oneshot(get("/sign-in"))
        .await
        .expect("sign in clerk");
    let body = body_string(clerk).await;
    assert!(
        body.contains("Sign in with your organization account"),
        "case=normal splash copy: {body}"
    );
}

#[tokio::test]
async fn responsive_and_focus_styles_are_served_and_gate_modals_are_promoted() {
    let router = harness(VerdictKind::Admin).await;
    let css = router
        .oneshot(get("/static/components.css"))
        .await
        .expect("css");
    assert_eq!(css.status(), StatusCode::OK, "case=css served");
    let css = body_string(css).await;
    assert!(
        css.contains("@media (max-width") && css.contains(":focus-visible"),
        "case=responsive layout and focus styles shipped"
    );

    let page = harness(VerdictKind::Admin)
        .await
        .oneshot(authed("/admin/teams"))
        .await
        .expect("page");
    let body = body_string(page).await;
    assert!(
        body.contains("showModal()") && body.contains("htmx:afterSwap"),
        "case=modal promotion script ships in shell: {body}"
    );
}

#[tokio::test]
async fn token_trace_toggle_roundtrip() {
    let router = harness(VerdictKind::Member).await;
    router
        .clone()
        .oneshot(authed_post("/tokens", "name=trace-tok"))
        .await
        .expect("create token");
    let list = router
        .clone()
        .oneshot(authed("/tokens"))
        .await
        .expect("list tokens");
    let list_body = body_string(list).await;
    let id_end = list_body
        .find("/trace/enable\"")
        .expect("trace enable link");
    let id_start = list_body[..id_end].rfind("/tokens/").expect("token id") + 8;
    let id = list_body[id_start..id_end].to_owned();

    let enabled = router
        .clone()
        .oneshot(htmx_post(&format!("/tokens/{id}/trace/enable"), ""))
        .await
        .expect("enable trace");
    assert_eq!(enabled.status(), StatusCode::OK, "case=enable trace ok");
    let body = body_string(enabled).await;
    assert_no_hydration_artifacts(&body, "token trace enable");
    assert!(
        body.contains("id=\"tokens-panel\""),
        "case=returns tokens panel: {body}"
    );
    assert!(
        body.contains(&format!("/tokens/{id}/trace/disable")),
        "case=flips to disable: {body}"
    );
    assert!(
        body.contains("aria-pressed=\"true\""),
        "case=pressed true: {body}"
    );

    let disabled = router
        .oneshot(htmx_post(&format!("/tokens/{id}/trace/disable"), ""))
        .await
        .expect("disable trace");
    assert_eq!(disabled.status(), StatusCode::OK, "case=disable trace ok");
    let body = body_string(disabled).await;
    assert!(
        body.contains(&format!("/tokens/{id}/trace/enable")),
        "case=flips to enable: {body}"
    );
}

#[tokio::test]
async fn admin_member_and_token_trace_toggles() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let user = UserId::new("user-1");
    seed_member(&storage, "user-1", "An Nguyen", "an@example.com").await;
    let token = ocp_kernel_accounts::DownstreamToken::new(
        DownstreamKeyId::new("tok-trace-1"),
        user,
        ocp_kernel_accounts::TokenName::new("laptop").expect("name"),
        ocp_kernel_accounts::TokenHash::from_bytes([0x11; 32]),
        ocp_kernel_accounts::TokenStatus::Active,
        NOW,
        None,
    );
    storage.create_token(&token).await.expect("seed token");

    let member_on = router
        .clone()
        .oneshot(htmx_post("/admin/members/user-1/trace/enable", ""))
        .await
        .expect("enable member trace");
    assert_eq!(member_on.status(), StatusCode::OK, "case=member trace on");
    let body = body_string(member_on).await;
    assert!(
        body.contains("/admin/members/user-1/trace/disable"),
        "case=member trace flipped to disable: {body}"
    );

    let token_on = router
        .clone()
        .oneshot(htmx_post(
            "/admin/members/user-1/tokens/tok-trace-1/trace/enable",
            "",
        ))
        .await
        .expect("enable token trace");
    assert_eq!(token_on.status(), StatusCode::OK, "case=token trace on");
    let body = body_string(token_on).await;
    assert!(
        body.contains("/admin/members/user-1/tokens/tok-trace-1/trace/disable"),
        "case=token trace flipped to disable: {body}"
    );

    let member_off = router
        .oneshot(htmx_post("/admin/members/user-1/trace/disable", ""))
        .await
        .expect("disable member trace");
    assert_eq!(member_off.status(), StatusCode::OK, "case=member trace off");
    let body = body_string(member_off).await;
    assert!(
        body.contains("/admin/members/user-1/trace/enable"),
        "case=member trace flipped to enable: {body}"
    );
}

#[tokio::test]
async fn admin_usage_renders_provider_comparison_panel() {
    let (router, storage) = harness_with_storage(VerdictKind::Admin).await;
    let observation = UsageObservation::new(
        ProtocolFamily::OpenAiResponses,
        Some("kimi-k3".to_owned()),
        ObservedTokens::new(Some(1_000), Some(250), None, Some(500), None),
        Some(ObservedCost::from_decimal_lexeme("0.005000".to_owned())),
        Some("subscription".to_owned()),
        None,
    );
    let record = record_from_observation(
        UsageRecordId::new("r-comp-1"),
        &observation,
        Attribution::new(
            UserId::new("user-1"),
            DownstreamKeyId::new("key-1"),
            KeyId::new("uk-1"),
            SessionId::new("sess-1"),
        ),
        RequestTiming::new(NOW * 1_000 - 1_000, Some(150), 1_150),
        UsageStatus::Completed,
    )
    .expect("valid record");
    storage.append_usage(record).await.expect("seed usage");

    let response = router
        .oneshot(authed("/admin/usage"))
        .await
        .expect("admin usage");
    assert_eq!(response.status(), StatusCode::OK, "case=admin usage ok");
    let body = body_string(response).await;
    for (needle, case) in [
        ("Provider &amp; model comparison", "comparison heading"),
        ("opencode-go", "provider name"),
        ("kimi-k3", "model name"),
        ("150ms", "avg ttft"),
        ("250.0 tok/s", "avg tps"),
        ("cache hit", "cache hit subline"),
        ("data may lag up to 60 seconds", "freshness note"),
    ] {
        assert!(body.contains(needle), "case={case}: {body}");
    }
}

#[tokio::test]
async fn request_drawer_renders_traced_body_and_phase1_metrics() {
    let (router, _storage, live) = harness_with_live(VerdictKind::Member).await;
    let mut entry = live_request("req-trace-1", "user-1", "kimi-k3");
    entry.request_body = Some(r#"{"prompt":"hello-trace"}"#.to_owned());
    entry.response_body =
        Some("event: message_start\ndata: {\"reply\":\"hi-trace\"}\n\ndata: [DONE]\n".to_owned());
    let mut xml_entry = live_request("req-trace-xml", "user-1", "kimi-k3");
    xml_entry.request_body = Some("<root><msg>hello-xml</msg></root>".to_owned());
    let mut chat_entry = live_request("req-trace-chat", "user-1", "kimi-k3");
    chat_entry.protocol = ProtocolFamily::AnthropicMessages;
    chat_entry.request_body = Some(
        r#"{"system":"You are helpful.","messages":[{"role":"user","content":"Hello there"},{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Read","input":{"path":"notes.txt"}}]},{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"file contents"}]}],"tools":[{"name":"Read","description":"Read a file from disk","input_schema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}}]}"#
            .to_owned(),
    );
    chat_entry.response_body = Some(concat!(
        "event: message_start\n",
        r#"data: {"type":"message_start","message":{}}"#,
        "\n\nevent: content_block_start\n",
        r#"data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}"#,
        "\n\nevent: content_block_delta\n",
        r#"data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Folded reply"}}"#,
        "\n\nevent: message_delta\n",
        r#"data: {"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}}"#,
        "\n"
    ).to_owned());
    {
        let mut guard = live.0.lock().expect("live lock");
        guard.push(entry);
        guard.push(xml_entry);
        guard.push(chat_entry);
    }

    let list = router
        .clone()
        .oneshot(authed("/requests"))
        .await
        .expect("requests page");
    let list_body = body_string(list).await;
    assert!(
        list_body.contains("1,000-entry in-memory buffer"),
        "case=buffer note: {list_body}"
    );
    assert!(
        list_body.contains("250.0 tok/s"),
        "case=tps in table: {list_body}"
    );

    let drawer = router
        .clone()
        .oneshot(authed("/requests/req-trace-1"))
        .await
        .expect("drawer");
    assert_eq!(drawer.status(), StatusCode::OK, "case=drawer ok");
    let body = body_string(drawer).await;
    for (needle, case) in [
        ("Open full-screen trace", "trace button"),
        (
            r#"data-open-dialog="trace-fullscreen-dialog""#,
            "open dialog attr",
        ),
        (r#"id="trace-fullscreen-dialog""#, "fullscreen dialog id"),
        ("fe-dialog fe-dialog--fullscreen", "fullscreen dialog class"),
        ("fe-trace-split", "split pane"),
        ("fe-trace-pane", "trace pane"),
        ("data-trace-mode=\"messages\"", "default messages mode"),
        ("data-trace-mode-btn", "mode toggle buttons"),
        ("fe-trace-chat", "chat preview"),
        ("Response — folded from 1 SSE events", "response divider"),
        (r#"<pre class="fe-trace-pre">"#, "trace pre"),
        (">JSON<", "json format badge"),
        (">SSE<", "sse format badge"),
        ("hello-trace", "traced request body"),
        ("hi-trace", "traced response body"),
        ("data: [DONE]", "sse done marker"),
        ("opencode-go", "provider"),
        ("subscription", "billing source"),
        ("250.0 tok/s", "tps metric"),
        ("reasoning tokens", "reasoning label"),
        ("cache read tokens", "cache read label"),
        ("cache write tokens", "cache write label"),
    ] {
        assert!(body.contains(needle), "case={case}: {body}");
    }
    assert!(
        body.contains(
            "Request body could not be reassembled as a conversation — switch to Raw to inspect it."
        ),
        "case=request-not-reassembled notice: {body}"
    );
    assert!(
        !body.contains("Request (raw — could not reassemble)"),
        "case=no raw fallback pane title in messages mode: {body}"
    );
    let chat_section = body
        .split_once("fe-trace-chat")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    assert!(
        !chat_section.contains("fe-trace-pane"),
        "case=no trace pane inside chat: {body}"
    );
    assert!(
        !chat_section.contains("Request (raw"),
        "case=no raw fallback inside chat: {body}"
    );
    let xml_drawer = router
        .clone()
        .oneshot(authed("/requests/req-trace-xml"))
        .await
        .expect("xml drawer");
    assert_eq!(xml_drawer.status(), StatusCode::OK, "case=xml drawer ok");
    let xml_body = body_string(xml_drawer).await;
    for (needle, case) in [
        (">XML<", "xml format badge"),
        ("hello-xml", "traced xml body"),
        ("No response body captured", "empty response placeholder"),
    ] {
        assert!(xml_body.contains(needle), "case={case}: {xml_body}");
    }

    let chat_drawer = router
        .oneshot(authed("/requests/req-trace-chat"))
        .await
        .expect("chat drawer");
    assert_eq!(chat_drawer.status(), StatusCode::OK, "case=chat drawer ok");
    let chat_body = body_string(chat_drawer).await;
    for (needle, case) in [
        ("data-trace-mode=\"messages\"", "chat default messages mode"),
        ("data-trace-mode-btn", "chat mode toggle buttons"),
        ("fe-trace-chat", "chat preview"),
        ("fe-chat-bubble", "chat bubble"),
        ("fe-chat-role--user", "user role gutter"),
        ("fe-chat-role--assistant", "assistant role gutter"),
        ("fe-chat-role--system", "system role gutter"),
        (">Hello there<", "folded user bubble"),
        (">Folded reply<", "folded assistant text_delta bubble"),
        ("You are helpful.", "folded system prompt"),
        ("System prompt — 16 chars", "system details summary"),
        (
            "Response — folded from 4 SSE events",
            "chat response divider",
        ),
        ("fe-chat-foot", "chat usage foot"),
        ("end_turn", "stop reason in foot"),
        ("out 3", "output tokens in foot"),
        ("fe-trace-split", "chat split pane retained"),
        (">SSE<", "chat sse format badge"),
        ("Available tools (1)", "available tools divider"),
        ("Declared in request — not calls", "tools caption"),
        ("fe-chat-tool--def", "tool definition card class"),
        ("input — 25 chars", "tool call input summary"),
        ("output — 13 chars", "tool result output summary"),
        ("toolu_1", "tool call id"),
        (">Read<", "tool definition name"),
        ("Read a file from disk", "tool definition description"),
        ("parameters schema", "tool schema details"),
        (r#""path": {"#, "tool schema content"),
    ] {
        assert!(chat_body.contains(needle), "case={case}: {chat_body}");
    }
    let chat_section = chat_body
        .split_once("fe-trace-chat")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    assert!(
        chat_section.contains("Available tools (1)") && chat_section.contains(">Read<"),
        "case=available tools section inside chat: {chat_body}"
    );
    // Tool declarations are request context: they lead the timeline,
    // before the first conversation message and the response divider.
    let tools_pos = chat_section
        .find("Available tools (1)")
        .expect("case=available tools divider present");
    let first_message_pos = chat_section
        .find("You are helpful.")
        .expect("case=first conversation message present");
    let response_pos = chat_section
        .find("Response — folded from 4 SSE events")
        .expect("case=response divider present");
    assert!(
        tools_pos < first_message_pos && tools_pos < response_pos,
        "case=tool declarations precede conversation and response: {chat_body}"
    );
    assert!(
        chat_section.contains(r#""path": {"#),
        "case=tool schema inside chat: {chat_body}"
    );
    // The tool result card head (immediately before its output summary)
    // carries the paired tool call's name, not a bare "tool result".
    let result_pos = chat_section
        .find("output — 13 chars")
        .expect("case=tool result output summary present");
    let result_head = &chat_section[..result_pos];
    let result_head = &result_head[result_head.rfind("fe-chat-tool__name").unwrap_or(0)..];
    assert!(
        result_head.contains(">Read<") && result_head.contains("toolu_1"),
        "case=tool result shows paired tool name: {chat_body}"
    );
}
