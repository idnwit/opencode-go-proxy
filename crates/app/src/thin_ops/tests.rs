//! Tests for thin-console provisioning transport and provider-call cost.

use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::State as AxumState;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, post};
use ocp_console_usecases::{ConsoleIdentity, IdentityProfile, SessionVerdict};
use ocp_internal_client::{ConsoleClient, InternalClient};
use ocp_kernel_accounts::{Role, UserId};
use serde_json::Value;

use super::{ThinIdentity, thin_console_ops};

const SERVICE_TOKEN: &str = "thin-ops-service-token-32-characters!";

#[derive(Default)]
struct FakeProvisionState {
    existing_member: bool,
    bodies: Vec<Value>,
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

fn identity_bundle(profile_calls: Arc<Mutex<usize>>) -> ThinIdentity {
    ThinIdentity {
        verify: Arc::new(|_token| Box::pin(async move { Ok(SessionVerdict::Invalid) })),
        profile: Arc::new(move |subject| {
            let profile_calls = Arc::clone(&profile_calls);
            Box::pin(async move {
                *profile_calls.lock().expect("profile calls") += 1;
                Ok(IdentityProfile::new(
                    subject,
                    "directory@example.com".to_owned(),
                    "Directory User".to_owned(),
                ))
            })
        }),
        revoke: Arc::new(|_session_id| Box::pin(async move { Ok(()) })),
    }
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
    let ops = thin_console_ops(client(&base), identity_bundle(Arc::clone(&profile_calls)));

    // No usable email claim at all: if this were a new member the account
    // service would reject it. Success therefore proves the cheap existing
    // member round and, crucially, the directory counter stays at zero.
    (ops.provision)(identity(None)).await.expect("provision");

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
    let ops = thin_console_ops(client(&base), identity_bundle(Arc::clone(&profile_calls)));

    (ops.provision)(identity(Some("claims@example.com")))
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
    let ops = thin_console_ops(client(&base), identity_bundle(Arc::clone(&profile_calls)));

    (ops.provision)(identity(None)).await.expect("provision");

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
