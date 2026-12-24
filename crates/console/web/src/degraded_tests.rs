//! Secret-exposure and degraded-backend tests: one-time plaintext survives a
//! failed refresh, storage failures never masquerade as absence or emptiness,
//! and secret-bearing responses stay out of browser caches.

use std::sync::{Arc, Mutex};

use axum::http::{Request, StatusCode};
use ocp_console_usecases::{
    AdminAliasView, AdminAliasesView, AdminFleetView, AdminMemberRow, AdminMemberView,
    AdminPoolView, AdminTeamRow, AdminTeamView, BrowserRequest, CompletedSignIn, ConsoleError,
    ConsoleIdentity, DashboardView, HistoryPage, NullPoolRuntime, Period, RejectedSession,
    RequestFilters, RequestRow, SessionToken, SessionVerdict, SignInStep, TokenCreation, TokenRow,
    TokenUsageView,
};
use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, PlaintextToken, Role, TeamId, TokenName, TokenStatus, UserId,
    hash_token,
};
use ocp_kernel_keypool::KeyId;
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::AccountStore;
use ocp_storage_inmem::InMemoryStorage;
use tower::ServiceExt;

use crate::ops::{ConsoleAliasOperations, ConsoleOperations};
use crate::testsupport::{
    NOW, NoopUpstream, ProgrammableVerifier, VerdictKind, authed, authed_post, body_string,
    harness, harness_with_live, harness_with_storage, seed_console_members,
};
use crate::{ConsoleWeb, WebConfig, console_router};

/// Operations whose backend fails; everything else reaches real use cases.
#[derive(Clone, Copy, Default)]
struct Faults {
    list_tokens: bool,
    revoke_token: bool,
    revoke_session: bool,
    history: bool,
}

struct FaultyOps {
    inner: ConsoleWeb<InMemoryStorage, NoopUpstream, ProgrammableVerifier>,
    faults: Faults,
}

/// Declares operations these tests never reach.
macro_rules! unused_ops {
    ($($name:ident($($arg:ty),*) -> $ret:ty;)*) => {
        $(async fn $name(&self, $(_: $arg),*) -> Result<$ret, ConsoleError> {
            Err(ConsoleError::Backend)
        })*
    };
}

impl ConsoleAliasOperations for FaultyOps {
    unused_ops! {
        aliases_view(ConsoleIdentity) -> AdminAliasesView;
        alias_detail(ConsoleIdentity, String) -> AdminAliasView;
        alias_shadowed(ConsoleIdentity, String) -> Vec<String>;
        create_alias(ConsoleIdentity, String) -> ();
        add_alias_target(ConsoleIdentity, String, String, String, u32, bool) -> ();
        set_alias_target_native_stop(ConsoleIdentity, String, String, String, bool) -> ();
        set_alias_target_weight(ConsoleIdentity, String, String, String, u32) -> ();
        remove_alias_target(ConsoleIdentity, String, String, String) -> ();
        set_alias_enabled(ConsoleIdentity, String, bool) -> ();
        delete_alias(ConsoleIdentity, String) -> ();
    }
}

impl ConsoleOperations for FaultyOps {
    async fn verify(&self, token: SessionToken) -> Result<SessionVerdict, ConsoleError> {
        ConsoleOperations::verify(&self.inner, token).await
    }
    fn session_token(&self, request: &BrowserRequest) -> Option<SessionToken> {
        ConsoleOperations::session_token(&self.inner, request)
    }
    async fn complete_sign_in(
        &self,
        request: &BrowserRequest,
    ) -> Option<Result<CompletedSignIn, ConsoleError>> {
        ConsoleOperations::complete_sign_in(&self.inner, request).await
    }
    fn next_sign_in_step(
        &self,
        request: &BrowserRequest,
        rejected: Option<RejectedSession>,
    ) -> SignInStep {
        ConsoleOperations::next_sign_in_step(&self.inner, request, rejected)
    }
    fn session_cookie_names(&self) -> &'static [&'static str] {
        ConsoleOperations::session_cookie_names(&self.inner)
    }
    async fn provision(&self, identity: ConsoleIdentity) -> Result<ConsoleIdentity, ConsoleError> {
        ConsoleOperations::provision(&self.inner, identity).await
    }
    async fn revoke_session(&self, session_id: String) -> Result<(), ConsoleError> {
        if self.faults.revoke_session {
            return Err(ConsoleError::Backend);
        }
        ConsoleOperations::revoke_session(&self.inner, session_id).await
    }
    async fn list_tokens(&self, identity: ConsoleIdentity) -> Result<Vec<TokenRow>, ConsoleError> {
        if self.faults.list_tokens {
            return Err(ConsoleError::Backend);
        }
        ConsoleOperations::list_tokens(&self.inner, identity).await
    }
    async fn create_token(
        &self,
        identity: ConsoleIdentity,
        name: TokenName,
    ) -> Result<TokenCreation, ConsoleError> {
        ConsoleOperations::create_token(&self.inner, identity, name).await
    }
    async fn revoke_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<(), ConsoleError> {
        if self.faults.revoke_token {
            return Err(ConsoleError::Backend);
        }
        ConsoleOperations::revoke_token(&self.inner, identity, token).await
    }
    async fn regenerate_token(
        &self,
        identity: ConsoleIdentity,
        token: DownstreamKeyId,
    ) -> Result<TokenCreation, ConsoleError> {
        ConsoleOperations::regenerate_token(&self.inner, identity, token).await
    }
    async fn history(
        &self,
        identity: ConsoleIdentity,
        filters: RequestFilters,
        cursor: Option<String>,
        limit: usize,
    ) -> Result<HistoryPage, ConsoleError> {
        if self.faults.history {
            return Err(ConsoleError::Backend);
        }
        ConsoleOperations::history(&self.inner, identity, filters, cursor, limit).await
    }
    async fn member_detail(
        &self,
        identity: ConsoleIdentity,
        user: UserId,
        period: Period,
        model_filter: Option<String>,
    ) -> Result<AdminMemberView, ConsoleError> {
        ConsoleOperations::member_detail(&self.inner, identity, user, period, model_filter).await
    }
    fn now_unix(&self) -> u64 {
        NOW
    }
    unused_ops! {
        dashboard(ConsoleIdentity, Period, Option<String>) -> DashboardView;
        token_usage(ConsoleIdentity, DownstreamKeyId, Period, Option<String>) -> TokenUsageView;
        admin_revoke_token(ConsoleIdentity, UserId, DownstreamKeyId) -> ();
        request_by_id(ConsoleIdentity, String) -> Option<RequestRow>;
        fleet(ConsoleIdentity, Period) -> AdminFleetView;
        set_private_policy(ConsoleIdentity, UserId, Option<QuotaPolicy>) -> ();
        create_team(ConsoleIdentity, String, QuotaPolicy) -> TeamId;
        update_team(ConsoleIdentity, TeamId, String, QuotaPolicy) -> ();
        delete_team(ConsoleIdentity, TeamId) -> ();
        add_member(ConsoleIdentity, TeamId, UserId) -> ();
        remove_member(ConsoleIdentity, TeamId, UserId) -> ();
        members_list(ConsoleIdentity) -> Vec<AdminMemberRow>;
        teams_list(ConsoleIdentity) -> Vec<AdminTeamRow>;
        team_detail(ConsoleIdentity, TeamId, Period, Option<String>) -> Option<AdminTeamView>;
        pool_view(ConsoleIdentity) -> AdminPoolView;
        add_pool_key(ConsoleIdentity, String) -> ();
        set_pool_key_enabled(ConsoleIdentity, KeyId, bool) -> ();
        set_pool_key_free_models_enabled(ConsoleIdentity, KeyId, bool) -> ();
        set_member_role(ConsoleIdentity, UserId, Role) -> ();
        set_member_enabled(ConsoleIdentity, UserId, bool) -> ();
        set_member_trace_enabled(ConsoleIdentity, UserId, bool) -> ();
        set_token_trace_enabled(ConsoleIdentity, DownstreamKeyId, bool) -> ();
        set_pool_key_trace_enabled(ConsoleIdentity, KeyId, bool) -> ();
        delete_pool_key(ConsoleIdentity, KeyId) -> ();
    }
}

async fn faulty_harness(kind: VerdictKind, faults: Faults) -> (axum::Router, InMemoryStorage) {
    let storage = InMemoryStorage::new();
    seed_console_members(&storage).await;
    let config = || {
        WebConfig::new("127.0.0.1:0".to_owned(), "http://localhost:3000".to_owned())
            .expect("valid config")
    };
    let inner = ConsoleWeb::new(
        storage.clone(),
        NoopUpstream,
        ProgrammableVerifier::new(kind),
        config(),
        Box::new(|| [7; 32]),
        Box::new(|| NOW),
        Box::new(NullPoolRuntime),
    );
    (
        console_router(FaultyOps { inner, faults }, config()),
        storage,
    )
}

/// Records warnings as `field=value` text.
#[derive(Clone, Default)]
struct WarningLog(Arc<Mutex<Vec<String>>>);

struct FieldText(String);

impl tracing::field::Visit for FieldText {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        self.0.push_str(&format!("{field}={value:?} "));
    }
}

impl tracing::Subscriber for WarningLog {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut text = FieldText(String::new());
        event.record(&mut text);
        self.0.lock().expect("log lock").push(text.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

impl WarningLog {
    fn install(&self) -> tracing::subscriber::DefaultGuard {
        tracing::subscriber::set_default(self.clone())
    }
    fn text(&self) -> String {
        self.0.lock().expect("log lock").join("\n")
    }
}

/// Seeds one active token for `user-1` created `age_days` ago.
async fn seed_token(storage: &InMemoryStorage, id: &str, age_days: u64) {
    let plaintext = PlaintextToken::new(format!("ocp_{}", "a".repeat(32))).expect("token shape");
    let token = DownstreamToken::new(
        DownstreamKeyId::new(id),
        UserId::new("user-1"),
        TokenName::new("old-laptop").expect("name"),
        hash_token(&plaintext),
        TokenStatus::Active,
        NOW - age_days * 86_400,
        None,
    );
    storage.create_token(&token).await.expect("seed token");
}

fn delete(path: &str) -> Request<axum::body::Body> {
    Request::builder()
        .method("DELETE")
        .uri(path)
        .header("cookie", "session=fake-test-token")
        .header("hx-request", "true")
        .body(axum::body::Body::empty())
        .expect("request")
}

fn cache_control(response: &axum::response::Response) -> Option<&str> {
    response
        .headers()
        .get("cache-control")
        .and_then(|value| value.to_str().ok())
}

#[tokio::test]
async fn shell_disables_and_purges_the_browser_history_cache() {
    let router = harness(VerdictKind::Member).await;
    let response = router.oneshot(authed("/tokens")).await.expect("response");
    let body = body_string(response).await.replace("&quot;", "\"");
    assert!(
        body.contains(r#"name="htmx-config""#)
            && body.contains(r#"{"historyCacheSize":0,"refreshOnHistoryMiss":true}"#),
        "case=history cache disabled"
    );
    assert!(
        body.contains("localStorage.removeItem('htmx-history-cache')"),
        "case=cache written by earlier console versions is purged on load"
    );
}

#[tokio::test]
async fn token_plaintext_responses_are_never_stored() {
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    let created = router
        .clone()
        .oneshot(authed_post("/tokens", "name=laptop"))
        .await
        .expect("response");
    assert_eq!(cache_control(&created), Some("no-store"), "case=create");
    seed_token(&storage, "tok-1", 1).await;
    let regenerated = router
        .oneshot(authed_post("/tokens/tok-1/regenerate", ""))
        .await
        .expect("response");
    assert_eq!(regenerated.status(), StatusCode::OK, "case=regenerated");
    assert_eq!(
        cache_control(&regenerated),
        Some("no-store"),
        "case=regenerate"
    );
}

#[tokio::test]
async fn request_detail_responses_are_never_stored() {
    let (router, _storage, live) = harness_with_live(VerdictKind::Member).await;
    let mut entry = crate::page_tests::live_request("req-1", "user-1", "kimi-k3");
    entry.request_body = Some("{}".to_owned());
    live.0.lock().expect("live lock").push(entry);
    let response = router
        .oneshot(authed("/requests/req-1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=drawer");
    assert_eq!(cache_control(&response), Some("no-store"), "case=drawer");
}

#[tokio::test]
async fn revoking_a_token_outside_the_visible_window_succeeds() {
    let (router, storage) = harness_with_storage(VerdictKind::Member).await;
    seed_token(&storage, "tok-old", 45).await;
    let response = router
        .oneshot(delete("/tokens/tok-old"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=revoked");
    let body = body_string(response).await;
    assert!(
        !body.contains("active") && !body.contains("Revoke"),
        "case=row stops looking active: {body}"
    );
    let tokens = storage
        .list_tokens(&UserId::new("user-1"))
        .await
        .expect("tokens");
    assert_eq!(
        tokens[0].status(),
        TokenStatus::Revoked,
        "case=stored revoked"
    );
}

#[tokio::test]
async fn revocation_maps_only_absence_to_not_found() {
    let router = harness(VerdictKind::Member).await;
    let absent = router
        .oneshot(delete("/tokens/missing"))
        .await
        .expect("response");
    assert_eq!(absent.status(), StatusCode::NOT_FOUND, "case=absent");

    let faults = Faults {
        revoke_token: true,
        ..Faults::default()
    };
    let (router, _storage) = faulty_harness(VerdictKind::Member, faults).await;
    let failed = router
        .oneshot(delete("/tokens/tok-1"))
        .await
        .expect("response");
    assert_eq!(
        failed.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "case=storage failure is not absence"
    );
}

#[tokio::test]
async fn revocation_succeeds_when_the_list_refresh_fails() {
    let faults = Faults {
        list_tokens: true,
        ..Faults::default()
    };
    let (router, storage) = faulty_harness(VerdictKind::Member, faults).await;
    seed_token(&storage, "tok-1", 1).await;
    let response = router
        .oneshot(delete("/tokens/tok-1"))
        .await
        .expect("response");
    assert_eq!(response.status(), StatusCode::OK, "case=revoke persisted");
}

#[tokio::test]
async fn minted_plaintext_survives_a_failed_list_refresh() {
    let faults = Faults {
        list_tokens: true,
        ..Faults::default()
    };
    for (path, form) in [("/tokens", "name=fresh"), ("/tokens/tok-1/regenerate", "")] {
        let (router, storage) = faulty_harness(VerdictKind::Member, faults).await;
        seed_token(&storage, "tok-1", 1).await;
        let log = WarningLog::default();
        let guard = log.install();
        let response = router
            .oneshot(authed_post(path, form))
            .await
            .expect("response");
        drop(guard);
        assert_eq!(response.status(), StatusCode::OK, "case={path} status");
        let body = body_string(response).await;
        let start = body.find("<code>ocp_").expect("plaintext revealed") + 6;
        let plaintext = &body[start..start + 36];
        assert!(
            !body.contains("hx-swap-oob"),
            "case={path} no table refresh"
        );
        let logged = log.text();
        assert!(
            logged.contains("console_backend_failure"),
            "case={path} failure logged: {logged}"
        );
        assert!(!logged.contains(plaintext), "case={path} no secret in logs");
    }
}

#[tokio::test]
async fn member_history_failure_renders_an_error_state() {
    let faults = Faults {
        history: true,
        ..Faults::default()
    };
    let (router, _storage) = faulty_harness(VerdictKind::Admin, faults).await;
    let log = WarningLog::default();
    let guard = log.install();
    let response = router
        .oneshot(authed("/admin/members/user-1"))
        .await
        .expect("response");
    drop(guard);
    assert_eq!(response.status(), StatusCode::OK, "case=page still renders");
    let body = body_string(response).await;
    assert!(
        body.contains("Request history could not be loaded."),
        "case=error state"
    );
    assert!(
        !body.contains("No requests this month."),
        "case=failure never renders as empty"
    );
    assert!(
        log.text().contains("console_backend_failure"),
        "case=logged"
    );
}

#[tokio::test]
async fn logout_logs_a_failed_session_revocation() {
    let faults = Faults {
        revoke_session: true,
        ..Faults::default()
    };
    let (router, _storage) = faulty_harness(VerdictKind::Member, faults).await;
    let log = WarningLog::default();
    let guard = log.install();
    let response = router
        .oneshot(authed_post("/logout", ""))
        .await
        .expect("response");
    drop(guard);
    assert!(response.status().is_redirection(), "case=still signs out");
    let logged = log.text();
    assert!(
        logged.contains("console_backend_failure"),
        "case=failure logged"
    );
    assert!(!logged.contains("sess-1"), "case=session id not logged");
}
