//! Tests for thin-console provisioning transport and provider-call cost.

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State as AxumState;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, post};
use ocp_console_usecases::{
    ConsoleError, ConsoleIdentity, IdentityDirectory, IdentityProfile, SessionToken,
    SessionVerdict, SessionVerifier,
};
use ocp_console_web::ConsoleOperations;
use ocp_internal_client::{ConsoleClient, InternalClient};
use ocp_kernel_accounts::{Role, UserId};
use serde_json::Value;

use super::ThinConsole;

const SERVICE_TOKEN: &str = "thin-ops-service-token-32-characters!";

#[derive(Default)]
struct FakeProvisionState {
    existing_member: bool,
    bodies: Vec<Value>,
}

/// Bodies captured by the fake admin endpoints.
#[derive(Default)]
struct FakeAdminState {
    policy_body: Option<Value>,
    forbid: bool,
}

async fn fake_set_policy(
    AxumState(state): AxumState<Arc<Mutex<FakeAdminState>>>,
    Json(body): Json<Value>,
) -> Response {
    let mut state = state.lock().expect("fake state");
    state.policy_body = Some(body);
    if state.forbid {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error": "console_forbidden"})),
        )
            .into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn fake_pool(AxumState(state): AxumState<Arc<Mutex<FakeAdminState>>>) -> Response {
    if state.lock().expect("fake state").forbid {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({"error": "console_forbidden"})),
        )
            .into_response();
    }
    Json(serde_json::json!({
        "rows": [{
            "key_id": "uk-1",
            "masked": "oc_sk_abcd…wxyz",
            "added_at_unix": 1,
            "lifecycle": "active",
            "cooldown_remaining_secs": null,
            "disabled_reason": null,
            "sticky_sessions": 3,
            "rolling": {"status": "ok", "percent": 12, "resets_at_unix": 99, "observed_at_unix": 10},
            "weekly": null,
            "monthly": null,
            "rate_limited_skip": false,
        }],
        "active": 1,
        "cooldown": 0,
        "disabled": 0,
        "total": 1,
        "sticky_total": 3,
        "next_cooldown_in_secs": null,
        "invalid_credential": 0,
        "manual": 0,
        "last_known": true,
    }))
    .into_response()
}

async fn fake_account_admin(forbid: bool) -> (String, Arc<Mutex<FakeAdminState>>) {
    let admin = Arc::new(Mutex::new(FakeAdminState {
        forbid,
        ..FakeAdminState::default()
    }));
    let router = Router::new()
        .route(
            "/internal/console/admin/members/{id}/policy",
            axum::routing::put(fake_set_policy),
        )
        .route(
            "/internal/console/admin/pool",
            axum::routing::get(fake_pool),
        )
        .with_state(Arc::clone(&admin));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake account");
    let addr = listener.local_addr().expect("fake account addr");
    tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve fake account");
    });
    (format!("http://{addr}"), admin)
}

async fn fake_provision(
    AxumState(state): AxumState<Arc<Mutex<FakeProvisionState>>>,
    Json(body): Json<Value>,
) -> Response {
    let mut state = state.lock().expect("fake state");
    let invalid = !body["email"]
        .as_str()
        .is_some_and(|email| email.contains('@'))
        || body["display_name"]
            .as_str()
            .is_none_or(|name| name.is_empty() || name.chars().count() > 64);
    state.bodies.push(body);
    if !state.existing_member && invalid {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"error": "invalid_console_input"})),
        )
            .into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn fake_account(existing_member: bool) -> (String, Arc<Mutex<FakeProvisionState>>) {
    let state = Arc::new(Mutex::new(FakeProvisionState {
        existing_member,
        ..FakeProvisionState::default()
    }));
    let router = Router::new()
        .route("/internal/console/provision", post(fake_provision))
        .with_state(Arc::clone(&state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind fake account");
    let addr = listener.local_addr().expect("fake account addr");
    tokio::spawn(async move {
        axum::serve(listener, router)
            .await
            .expect("serve fake account");
    });
    (format!("http://{addr}"), state)
}

fn client(base_url: &str) -> ConsoleClient {
    let token = ocp_internal_api::ServiceToken::new(SERVICE_TOKEN).expect("token");
    let client = InternalClient::new(base_url.to_owned(), token).expect("client");
    ConsoleClient::new(client)
}

struct TestIdentity {
    profile_calls: Arc<Mutex<usize>>,
}

impl SessionVerifier for TestIdentity {
    async fn verify(&self, _token: &SessionToken) -> Result<SessionVerdict, ConsoleError> {
        Ok(SessionVerdict::Invalid)
    }
}

impl IdentityDirectory for TestIdentity {
    async fn profile(&self, subject: &str) -> Result<IdentityProfile, ConsoleError> {
        *self.profile_calls.lock().expect("profile calls") += 1;
        Ok(IdentityProfile::new(
            subject.to_owned(),
            "directory@example.com".to_owned(),
            "Directory User".to_owned(),
        ))
    }

    async fn revoke_session(&self, _session_id: &str) -> Result<(), ConsoleError> {
        Ok(())
    }
}

fn identity_bundle(profile_calls: Arc<Mutex<usize>>) -> TestIdentity {
    TestIdentity { profile_calls }
}

fn identity(email: Option<&str>) -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-1"), Role::Member, "session-1".to_owned())
        .with_email(email.map(str::to_owned))
        .with_org_role(Some("admin".to_owned()))
}

#[tokio::test]
async fn existing_member_provision_never_calls_identity_directory() {
    let (base, state) = fake_account(true).await;
    let profile_calls = Arc::new(Mutex::new(0usize));
    let ops = ThinConsole::new(client(&base), identity_bundle(Arc::clone(&profile_calls)));

    // No usable email claim at all: if this were a new member the account
    // service would reject it. Success therefore proves the cheap existing
    // member round and, crucially, the directory counter stays at zero.
    ops.provision(identity(None)).await.expect("provision");

    assert_eq!(
        *profile_calls.lock().expect("profile calls"),
        0,
        "case=existing-no-directory-call"
    );
    let state = state.lock().expect("fake state");
    assert_eq!(state.bodies.len(), 1, "case=one-internal-call");
    assert_eq!(
        state.bodies[0]["org_role"], "admin",
        "case=org-role-forwarded"
    );
}

#[tokio::test]
async fn sufficient_claims_provision_new_member_without_directory() {
    let (base, state) = fake_account(false).await;
    let profile_calls = Arc::new(Mutex::new(0usize));
    let ops = ThinConsole::new(client(&base), identity_bundle(Arc::clone(&profile_calls)));

    ops.provision(identity(Some("claims@example.com")))
        .await
        .expect("provision");

    assert_eq!(
        *profile_calls.lock().expect("profile calls"),
        0,
        "case=claims-no-directory-call"
    );
    let state = state.lock().expect("fake state");
    assert_eq!(state.bodies.len(), 1, "case=one-internal-call");
    assert_eq!(
        state.bodies[0]["email"], "claims@example.com",
        "case=claim-email"
    );
    assert_eq!(
        state.bodies[0]["display_name"], "claims@example.com",
        "case=email-display-fallback"
    );
}

#[tokio::test]
async fn insufficient_claims_fall_back_to_identity_directory_once() {
    let (base, state) = fake_account(false).await;
    let profile_calls = Arc::new(Mutex::new(0usize));
    let ops = ThinConsole::new(client(&base), identity_bundle(Arc::clone(&profile_calls)));

    ops.provision(identity(None)).await.expect("provision");

    assert_eq!(
        *profile_calls.lock().expect("profile calls"),
        1,
        "case=directory-called-once"
    );
    let state = state.lock().expect("fake state");
    assert_eq!(state.bodies.len(), 2, "case=retry-after-invalid");
    assert_eq!(state.bodies[0]["email"], "", "case=first-claims-attempt");
    assert_eq!(
        state.bodies[1]["email"], "directory@example.com",
        "case=second-directory-profile"
    );
    assert_eq!(
        state.bodies[1]["display_name"], "Directory User",
        "case=directory-display-name"
    );
}

// --- thin admin wiring ---

fn admin_identity() -> ConsoleIdentity {
    ConsoleIdentity::new(UserId::new("user-admin"), Role::Admin, "s".to_owned())
}

#[tokio::test]
async fn set_private_policy_crosses_wire_in_policy_shape() {
    let (base, state) = fake_account_admin(false).await;
    let ops = ThinConsole::new(client(&base), identity_bundle(Arc::new(Mutex::new(0))));

    let mut dimensions = std::collections::BTreeMap::new();
    dimensions.insert(
        ocp_kernel_quota::Dimension::TokensTotal,
        ocp_kernel_quota::QuotaBound::Finite(500),
    );
    let policy = ocp_kernel_quota::QuotaPolicy::from_dimensions(dimensions);
    ops.set_private_policy(admin_identity(), UserId::new("user-member"), Some(policy))
        .await
        .expect("set policy");

    let state = state.lock().expect("fake state");
    let body = state.policy_body.as_ref().expect("policy body");
    assert_eq!(
        body["policy"]["dimensions"][0]["dimension"], "tokens.total",
        "case=dimension-wire-key"
    );
    assert_eq!(
        body["policy"]["dimensions"][0]["bound"]["limit"], 500,
        "case=bound-limit"
    );
}

#[tokio::test]
async fn pool_view_parses_last_known_rows() {
    let (base, _state) = fake_account_admin(false).await;
    let ops = ThinConsole::new(client(&base), identity_bundle(Arc::new(Mutex::new(0))));

    let view = ops.pool_view(admin_identity()).await.expect("pool view");
    assert!(view.last_known, "case=last-known");
    assert_eq!(view.total, 1, "case=one-row");
    let row = &view.rows[0];
    assert_eq!(row.key_id.as_str(), "uk-1", "case=row-id");
    assert_eq!(row.sticky_sessions, 3, "case=sticky");
    assert_eq!(
        row.rolling.as_ref().map(|m| m.percent()),
        Some(12),
        "case=rolling-meter"
    );
}

#[tokio::test]
async fn admin_errors_map_fail_closed() {
    let (base, _state) = fake_account_admin(true).await;
    let ops = ThinConsole::new(client(&base), identity_bundle(Arc::new(Mutex::new(0))));

    let error = ops
        .set_private_policy(admin_identity(), UserId::new("user-member"), None)
        .await
        .expect_err("forbidden propagates");
    assert_eq!(
        error,
        ocp_console_usecases::ConsoleError::Forbidden,
        "case=forbidden-mapped"
    );
    let error = match ops.pool_view(admin_identity()).await {
        Err(error) => error,
        Ok(_) => panic!("pool forbidden expected"),
    };
    assert_eq!(
        error,
        ocp_console_usecases::ConsoleError::Forbidden,
        "case=pool-forbidden-mapped"
    );
}
