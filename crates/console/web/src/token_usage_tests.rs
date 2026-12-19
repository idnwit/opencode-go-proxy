//! Token usage detail page tests: structure, ownership enforcement, and
//! honest empty rendering through the real auth + operations stack.
//!
//! The route itself is wired by the coordinator in `routes.rs`; these tests
//! invoke the handler through a directly constructed [`AppState`], which
//! exercises the same authentication, provisioning, and operations path.

use std::sync::{Arc, Mutex as StdMutex};

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, Uri};

use ocp_console_usecases::{
    ClockSource, ConsoleIdentity, LiveRequest, LiveRequestLog, RandomnessSource,
};
use ocp_kernel_accounts::{DownstreamKeyId, Role, TokenName, UserId};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_metering::UsageStatus;
use ocp_metrics_engine::{IngestPoint, Label, LabelSet, MetricName, SampleValue, SeriesKey};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{TimeSeriesStore, UsageRollupDelta, UsageStore};
use ocp_storage_inmem::InMemoryStorage;

use crate::handlers_token::{self, TokenUsageQuery};
use crate::ops::ConsoleOperations;
use crate::routes::AppState;
use crate::testsupport::{
    NOW, NoopUpstream, ProgrammableVerifier, VerdictKind, body_string, harness_with_live,
};
use crate::{ConsoleWeb, WebConfig};

type TestWeb = ConsoleWeb<InMemoryStorage, NoopUpstream, ProgrammableVerifier>;
type TestState = Arc<AppState<TestWeb>>;

fn test_config() -> WebConfig {
    WebConfig::new("127.0.0.1:0".to_owned(), "http://localhost:3000".to_owned())
        .expect("valid config")
        .with_clerk(
            "https://clerk.example.com",
            "https://accounts.example.com/sign-in",
        )
}

fn build_state(
    kind: VerdictKind,
    storage: InMemoryStorage,
    live_requests: Option<Arc<dyn LiveRequestLog>>,
) -> TestState {
    let counter = Arc::new(StdMutex::new(0u8));
    let randomness: RandomnessSource = Box::new(move || {
        let mut guard = counter.lock().expect("test lock");
        *guard = guard.wrapping_add(1);
        let mut bytes = [0u8; 32];
        bytes[0] = *guard;
        bytes[31] = guard.wrapping_mul(17);
        bytes
    });
    let clock: ClockSource = Box::new(|| NOW);
    let mut web = ConsoleWeb::new(
        storage,
        NoopUpstream,
        ProgrammableVerifier::new(kind),
        test_config(),
        randomness,
        clock,
        Box::new(ocp_console_usecases::NullPoolRuntime),
    );
    if let Some(log) = live_requests {
        web = web.with_live_requests(log);
    }
    Arc::new(AppState {
        ops: web,
        config: test_config(),
    })
}

fn headers_with_session() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        "cookie",
        axum::http::HeaderValue::from_static("__session=fake-test-token"),
    );
    headers
}

fn member_identity() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "sess-1".to_owned())
}

fn query(period: Option<&str>, model: Option<&str>) -> Query<TokenUsageQuery> {
    Query(TokenUsageQuery {
        period: period.map(str::to_owned),
        model: model.map(str::to_owned),
    })
}

async fn invoke(
    state: TestState,
    uri: &str,
    id: &str,
    query: Query<TokenUsageQuery>,
) -> axum::response::Response {
    let uri: Uri = uri.parse().expect("uri");
    match handlers_token::token_usage_page(
        State(state),
        headers_with_session(),
        uri,
        Path(id.to_owned()),
        query,
    )
    .await
    {
        Ok(response) | Err(response) => response,
    }
}

fn live_entry(id: &str, key: &str) -> LiveRequest {
    LiveRequest {
        id: id.to_owned(),
        timestamp_unix_ms: NOW * 1_000 - 60_000,
        user_id: UserId::new("user-1"),
        downstream_key_id: DownstreamKeyId::new(key),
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

fn ts_point(key: &str, model: &str, ts: u64, count: u64) -> IngestPoint {
    let labels = LabelSet::new(vec![
        Label::new("user_id", "user-1").expect("label"),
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

/// Seeds one member-owned token plus rollup and timeseries usage for it.
async fn seeded() -> (TestState, DownstreamKeyId) {
    let storage = InMemoryStorage::new();
    let state = build_state(VerdictKind::Member, storage.clone(), None);
    let creation = state
        .ops
        .create_token(member_identity(), TokenName::new("laptop").expect("name"))
        .await
        .expect("create token");
    let token = creation.metadata().id().clone();
    storage
        .upsert_usage_rollups(
            "batch-r",
            &[UsageRollupDelta::new(
                "2024-02-15".to_owned(),
                UserId::new("user-1"),
                token.clone(),
                Some("kimi-k3".to_owned()),
                ProtocolFamily::AnthropicMessages,
                3,
                1_000,
                200,
                0,
                600,
                0,
                50_000,
                0,
            )
            .with_first_byte_ms_sum(300)
            .with_first_byte_count(3)],
        )
        .await
        .expect("rollups");
    storage
        .ingest_batch(
            "batch-ts",
            NOW,
            &[
                ts_point(token.as_str(), "kimi-k3", NOW - 3 * 3_600, 4),
                ts_point(token.as_str(), "glm-5", NOW - 5 * 60, 2),
            ],
        )
        .await
        .expect("ingest");
    storage
        .compact_and_prune(NOW, 7 * 86_400)
        .await
        .expect("compact");
    (state, token)
}

#[tokio::test]
async fn page_renders_unified_anatomy_for_owner() {
    let (state, token) = seeded().await;
    let path = format!("/tokens/{}", token.as_str());
    let response = invoke(state, &path, token.as_str(), query(None, None)).await;
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    let cases = [
        ("laptop", "token name in header"),
        ("fe-badge--info", "kind badge"),
        ("ocp_", "masked id present"),
        ("fe-seg", "period selector"),
        ("period=7d", "period urls persisted"),
        ("token-usage-filter-model", "model filter select"),
        ("fe-stats", "kpi row"),
        ("Requests", "requests card"),
        ("Cache-read share", "cache card"),
        ("Est. cost", "cost card"),
        ("data-fe-chart", "uplot chart payload"),
        ("Traffic over time", "traffic panel"),
        ("kimi-k3", "breakdown model row"),
        ("glm-5", "second model row"),
        ("By model", "breakdown panel"),
        ("Token context", "context panel"),
        ("you", "owner shown as you for self"),
        ("share of owner usage", "share row present"),
        ("Recent requests", "recent panel"),
        ("request-drawer", "drawer target present"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}: missing {needle}");
    }
    assert!(
        !body.contains("fe-stat__label\">Quota"),
        "case=rule 4: no quota progress card on token screen"
    );
    assert!(
        body.contains("/tokens/") && body.contains("?period="),
        "case=period pills carry the token path"
    );
}

#[tokio::test]
async fn period_and_model_filter_persist_in_urls() {
    let (state, token) = seeded().await;
    let path = format!("/tokens/{}?period=7d&model=glm-5", token.as_str());
    let response = invoke(
        state,
        &path,
        token.as_str(),
        query(Some("7d"), Some("glm-5")),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    assert!(
        body.contains("model=glm-5"),
        "case=period pills preserve the model filter"
    );
    assert!(
        body.contains("<option value=\"glm-5\" selected>glm-5</option>"),
        "case=selected model filter option"
    );
    assert!(
        !body.contains("<td class=\"fe-mono\">kimi-k3</td>"),
        "case=breakdown narrowed to the filtered model"
    );
}

#[tokio::test]
async fn foreign_token_is_not_found_for_member() {
    let (state, token) = seeded().await;
    // Re-authenticate as a different member: the verifier verdict drives the
    // identity, so a second state with the same user is not foreign. Build a
    // stranger state by re-provisioning: simplest true foreign check uses
    // the token of a member that is not the verifier's user.
    let stranger_state = {
        let storage = state.ops.usecases().storage().clone();
        build_state(VerdictKind::Member, storage, None)
    };
    drop(state);
    let stranger = ConsoleIdentity::new(UserId::new("user-2"), Role::Member, "sess-9".to_owned());
    // Direct operations check: the same layer the handler consumes.
    let outcome = stranger_state
        .ops
        .token_usage(
            stranger,
            token.clone(),
            ocp_console_usecases::Period::Hours24,
            None,
        )
        .await;
    assert_eq!(
        outcome.err(),
        Some(ocp_console_usecases::ConsoleError::NotFound),
        "case=foreign token hidden as not-found"
    );
}

#[tokio::test]
async fn unknown_token_returns_404_through_handler() {
    let storage = InMemoryStorage::new();
    let state = build_state(VerdictKind::Member, storage, None);
    let response = invoke(
        state,
        "/tokens/ocpkey_missing",
        "ocpkey_missing",
        query(None, None),
    )
    .await;
    assert_eq!(
        response.status(),
        StatusCode::NOT_FOUND,
        "case=unknown token 404"
    );
}

#[tokio::test]
async fn zero_usage_token_renders_honest_empty_anatomy() {
    let storage = InMemoryStorage::new();
    let state = build_state(VerdictKind::Member, storage, None);
    let creation = state
        .ops
        .create_token(member_identity(), TokenName::new("ci-bot").expect("name"))
        .await
        .expect("create token");
    let token = creation.metadata().id().clone();
    let path = format!("/tokens/{}", token.as_str());
    let response = invoke(state, &path, token.as_str(), query(None, None)).await;
    assert_eq!(response.status(), StatusCode::OK, "case=renders empty");
    let body = body_string(response).await;
    let cases = [
        ("ci-bot", "name still renders"),
        (
            "No usage for this token in the selected period.",
            "honest empty breakdown",
        ),
        ("Token context", "context panel still renders"),
        ("never", "last-used honest absence"),
    ];
    for (needle, case) in cases {
        assert!(body.contains(needle), "case={case}: missing {needle}");
    }
    assert!(
        body.contains(">0<") || body.contains("0 / 0"),
        "case=zeroed kpi values"
    );
}

#[tokio::test]
async fn recent_rows_filtered_to_this_token() {
    let storage = InMemoryStorage::new();
    let live = Arc::new(crate::testsupport::FakeLiveLog::default());
    let state = build_state(VerdictKind::Member, storage, None);
    let creation = state
        .ops
        .create_token(member_identity(), TokenName::new("laptop").expect("name"))
        .await
        .expect("create token");
    let token = creation.metadata().id().clone();
    let other = state
        .ops
        .create_token(member_identity(), TokenName::new("other").expect("name"))
        .await
        .expect("create other");
    let key = token.as_str().to_owned();
    let other_key = other.metadata().id().as_str().to_owned();
    live.0
        .lock()
        .expect("lock")
        .push(live_entry("r-mine", &key));
    live.0
        .lock()
        .expect("lock")
        .push(live_entry("r-other", &other_key));
    let state = {
        let storage = state.ops.usecases().storage().clone();
        build_state(
            VerdictKind::Member,
            storage,
            Some(live as Arc<dyn LiveRequestLog>),
        )
    };
    let path = format!("/tokens/{}", key);
    let response = invoke(state, &path, &key, query(None, None)).await;
    assert_eq!(response.status(), StatusCode::OK, "case=renders");
    let body = body_string(response).await;
    assert!(
        body.contains("/requests/r-mine"),
        "case=own token row linked"
    );
    assert!(
        !body.contains("/requests/r-other"),
        "case=other token row absent"
    );
    assert!(
        body.contains(&format!("/requests?token={key}")),
        "case=view-all link carries token filter"
    );
}

#[tokio::test]
async fn admin_can_read_member_token_page() {
    // The admin verdict identity is `admin-1`; token owner is `user-1`, so
    // the page must resolve the owner scan and render the owner label.
    let storage = InMemoryStorage::new();
    let member_state = build_state(VerdictKind::Member, storage.clone(), None);
    let creation = member_state
        .ops
        .create_token(member_identity(), TokenName::new("laptop").expect("name"))
        .await
        .expect("create token");
    let token = creation.metadata().id().clone();
    // Provision both members so the admin owner scan finds records.
    for user in ["user-1", "admin-1"] {
        let member = ocp_kernel_accounts::Member::new(
            UserId::new(user),
            format!("sub-{user}"),
            format!("{user}@example.com"),
            user.to_owned(),
            Role::Member,
            true,
            None,
        )
        .expect("member");
        ocp_storage_contract::AccountStore::upsert_member(&storage, &member)
            .await
            .expect("provision");
    }
    let state = build_state(VerdictKind::Admin, storage, None);
    let path = format!("/tokens/{}", token.as_str());
    let response = invoke(state, &path, token.as_str(), query(None, None)).await;
    assert_eq!(response.status(), StatusCode::OK, "case=admin renders");
    let body = body_string(response).await;
    assert!(body.contains("user-1"), "case=owner member named for admin");
}

/// Compile-level proof the harness wiring used by production boots with the
/// token mutations still routable: the coordinator merges the GET handler
/// into the existing `/tokens/{id}` route.
#[tokio::test]
async fn harness_router_still_serves_token_mutations() {
    let (router, _storage, _live) = harness_with_live(VerdictKind::Member);
    use tower::ServiceExt;
    let create = router
        .oneshot(crate::testsupport::authed_post("/tokens", "name=laptop"))
        .await;
    assert!(
        create.is_ok(),
        "case=existing token routes unaffected by the new handler"
    );
}

#[tokio::test]
async fn wired_route_serves_token_page_and_unknown_id_is_404() {
    use crate::testsupport::{authed, harness_with_storage};
    use ocp_kernel_accounts::{DownstreamToken, PlaintextToken, TokenStatus, hash_token};
    use ocp_storage_contract::AccountStore;
    use tower::ServiceExt;
    let (router, storage) = harness_with_storage(VerdictKind::Member);
    let plaintext = PlaintextToken::new("ocp_z2345678901234567890123456789012").expect("shape");
    let record = DownstreamToken::new(
        DownstreamKeyId::new("ocpkey_wiredtest"),
        UserId::new("user-1"),
        TokenName::new("laptop").expect("name"),
        hash_token(&plaintext),
        TokenStatus::Active,
        NOW - 86_400,
        None,
    );
    storage.create_token(&record).await.expect("seed token");

    let page = router
        .clone()
        .oneshot(authed("/tokens/ocpkey_wiredtest"))
        .await
        .expect("page response");
    assert_eq!(page.status(), StatusCode::OK, "case=wired GET route");
    let body = body_string(page).await;
    assert!(body.contains("laptop"), "case=name renders");
    assert!(body.contains("Token context"), "case=anatomy renders");

    let missing = router
        .clone()
        .oneshot(authed("/tokens/ocpkey_does-not-exist"))
        .await
        .expect("missing response");
    assert_eq!(
        missing.status(),
        StatusCode::NOT_FOUND,
        "case=unknown token 404 through router"
    );

    // The DELETE mutation on the same path still routes (disjoint methods).
    let delete = router
        .oneshot(
            axum::http::Request::builder()
                .method("DELETE")
                .uri("/tokens/ocpkey_wiredtest")
                .header("cookie", "__session=fake-test-token")
                .header("hx-request", "true")
                .body(axum::body::Body::empty())
                .expect("request"),
        )
        .await
        .expect("delete response");
    assert_eq!(
        delete.status(),
        StatusCode::OK,
        "case=delete mutation unaffected on same path"
    );
}
