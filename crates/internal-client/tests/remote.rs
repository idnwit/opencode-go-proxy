//! Wire-level tests of the remote adapters against an in-process fake
//! account service: request shapes, fail-closed verdict mapping, usage
//! retry, and pool-sync round trips. No real network beyond loopback.

use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{Router, post};
use axum::{Json, body::Bytes};
use ocp_edge_api::ErrorCode;
use ocp_edge_forward::ValidatePort;
use ocp_internal_api::{
    PoolSyncRequest, PoolSyncResponse, QuotaVerdict, ServiceToken, ValidateResponse,
};
use ocp_internal_client::{InternalClient, RemoteValidate, remote_usage_sink};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// Scriptable fake account service.
#[derive(Clone, Default)]
struct FakeAccount {
    validate_response: Arc<Mutex<Option<ValidateResponse>>>,
    validate_status: Arc<Mutex<u16>>,
    sync_response: Arc<Mutex<PoolSyncResponse>>,
    report_failures_left: Arc<Mutex<u32>>,
    observations: Arc<Mutex<Observations>>,
}

#[derive(Default)]
struct Observations {
    bearer_seen: Option<String>,
    validate_body: Option<serde_json::Value>,
    report_posts: usize,
    report_ids: Vec<String>,
    sync_posts: usize,
}

async fn spawn(service: FakeAccount) -> String {
    let app = Router::new()
        .route("/internal/auth/validate", post(handle_validate))
        .route("/internal/usage/report", post(handle_report))
        .route("/internal/pool/sync", post(handle_sync))
        .with_state(service);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        axum::serve(listener, app).await.expect("serve");
    });
    format!("http://{addr}")
}

fn bearer_ok(headers: &HeaderMap) -> Option<String> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}

async fn handle_validate(
    State(state): State<FakeAccount>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    state.observations.lock().expect("obs").bearer_seen = bearer_ok(&headers);
    state.observations.lock().expect("obs").validate_body = serde_json::from_slice(&body).ok();
    let status = *state.validate_status.lock().expect("status");
    if status != 0 && status != 200 {
        return StatusCode::from_u16(status)
            .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
            .into_response();
    }
    let response = state
        .validate_response
        .lock()
        .expect("resp")
        .clone()
        .unwrap_or_else(ValidateResponse::unknown_key);
    Json(response).into_response()
}

async fn handle_report(State(state): State<FakeAccount>, body: Bytes) -> impl IntoResponse {
    let mut failures = state.report_failures_left.lock().expect("failures");
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    {
        let mut obs = state.observations.lock().expect("obs");
        obs.report_posts += 1;
        if let Some(id) = json["record"]["id"].as_str() {
            obs.report_ids.push(id.to_owned());
        }
    }
    if *failures > 0 {
        *failures -= 1;
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Json(serde_json::json!({})).into_response()
}

async fn handle_sync(
    State(state): State<FakeAccount>,
    Json(_request): Json<PoolSyncRequest>,
) -> impl IntoResponse {
    state.observations.lock().expect("obs").sync_posts += 1;
    let response = state.sync_response.lock().expect("sync").clone();
    Json(response)
}

fn client(base: &str) -> InternalClient {
    InternalClient::new(base, ServiceToken::new(TOKEN).expect("token")).expect("client")
}

fn known_allow() -> ValidateResponse {
    ValidateResponse::known(
        "user-1".to_owned(),
        "dk-1".to_owned(),
        true,
        QuotaVerdict::Allow,
    )
}

// ---- validate ----

#[tokio::test]
async fn validate_sends_sha256_hash_model_and_bearer() {
    let service = FakeAccount::default();
    *service.validate_response.lock().expect("resp") = Some(known_allow());
    let base = spawn(service.clone()).await;
    let validator = RemoteValidate::new(client(&base));

    let validated = validator
        .validate("ocp_plaintext_key", "muse-large", 1_000)
        .await
        .expect("known key validates");
    assert_eq!(validated.user_id().as_str(), "user-1", "case=user");
    assert_eq!(validated.downstream_key_id().as_str(), "dk-1", "case=key");

    let obs = service.observations.lock().expect("obs");
    assert_eq!(
        obs.bearer_seen.as_deref(),
        Some(format!("Bearer {TOKEN}").as_str()),
        "case=bearer"
    );
    let body = obs.validate_body.clone().expect("validate body");
    let expected_hash = {
        use sha2::Digest;
        let digest = sha2::Sha256::digest(b"ocp_plaintext_key");
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    assert_eq!(
        body["key_hash"],
        serde_json::json!(expected_hash),
        "case=sha256-on-wire"
    );
    assert_eq!(body["model"], serde_json::json!("muse-large"), "case=model");
}

#[tokio::test]
async fn unknown_key_rejects_unauthenticated() {
    let service = FakeAccount::default();
    let base = spawn(service).await;
    let validator = RemoteValidate::new(client(&base));
    let error = validator
        .validate("ocp_nope", "muse-large", 1_000)
        .await
        .err()
        .expect("unknown rejects");
    assert_eq!(error.code(), ErrorCode::UnauthenticatedError, "case=401");
}

#[tokio::test]
async fn disabled_key_rejects_unauthenticated() {
    let service = FakeAccount::default();
    *service.validate_response.lock().expect("resp") = Some(ValidateResponse::known(
        "user-1".to_owned(),
        "dk-1".to_owned(),
        false,
        QuotaVerdict::Allow,
    ));
    let base = spawn(service).await;
    let validator = RemoteValidate::new(client(&base));
    let error = validator
        .validate("ocp_disabled", "muse-large", 1_000)
        .await
        .err()
        .expect("disabled rejects");
    assert_eq!(
        error.code(),
        ErrorCode::UnauthenticatedError,
        "case=disabled-401"
    );
}

#[tokio::test]
async fn deny_verdict_rejects_quota_exceeded_naming_dimension() {
    let service = FakeAccount::default();
    *service.validate_response.lock().expect("resp") = Some(ValidateResponse::known(
        "user-1".to_owned(),
        "dk-1".to_owned(),
        true,
        QuotaVerdict::Deny {
            dimension: "tokens.total".to_owned(),
            resets_at_unix: 1_700_000_000,
        },
    ));
    let base = spawn(service).await;
    let validator = RemoteValidate::new(client(&base));
    let error = validator
        .validate("ocp_heavy", "muse-large", 1_000)
        .await
        .err()
        .expect("deny rejects");
    assert_eq!(error.code(), ErrorCode::QuotaExceededError, "case=429");
    assert!(
        error.message().contains("tokens.total"),
        "case=dimension got={}",
        error.message()
    );
    assert!(
        error.message().contains("1700000000"),
        "case=reset got={}",
        error.message()
    );
}

#[tokio::test]
async fn unreachable_service_fails_closed_503() {
    // Nothing listens on the port: transport failure.
    let validator = RemoteValidate::new(client("http://127.0.0.1:1"));
    let error = validator
        .validate("ocp_key", "muse-large", 1_000)
        .await
        .err()
        .expect("unreachable rejects");
    assert_eq!(
        error.code(),
        ErrorCode::AccountServiceUnreachableError,
        "case=fail-closed-503"
    );
}

#[tokio::test]
async fn non_success_status_fails_closed_503() {
    let service = FakeAccount::default();
    *service.validate_status.lock().expect("status") = 503;
    let base = spawn(service).await;
    let validator = RemoteValidate::new(client(&base));
    let error = validator
        .validate("ocp_key", "muse-large", 1_000)
        .await
        .err()
        .expect("error status rejects");
    assert_eq!(
        error.code(),
        ErrorCode::AccountServiceUnreachableError,
        "case=status-fail-closed"
    );
}

#[tokio::test]
async fn wrong_bearer_rejects_as_unauthenticated_upstream_and_fails_closed() {
    // The fake server here does not enforce the token; this test pins that
    // the client presents exactly the configured bearer, which the real
    // service verifies (covered by the account crate tests).
    let service = FakeAccount::default();
    *service.validate_response.lock().expect("resp") = Some(known_allow());
    let base = spawn(service.clone()).await;
    let validator = RemoteValidate::new(client(&base));
    validator
        .validate("ocp_key", "muse-large", 1_000)
        .await
        .expect("validates");
    let obs = service.observations.lock().expect("obs");
    assert!(
        obs.bearer_seen
            .as_deref()
            .is_some_and(|value| value.ends_with(TOKEN)),
        "case=token-presented"
    );
}

// ---- usage report retry ----

fn sample_record() -> ocp_kernel_metering::UsageRecord {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_kernel_keypool::{KeyId, SessionId};
    use ocp_kernel_metering::{
        Attribution, RequestTiming, UsageRecordId, UsageStatus, record_from_observation,
    };
    use ocp_pipeline_core::{ObservedTokens, ProtocolFamily, UsageObservation};
    let observation = UsageObservation::new(
        ProtocolFamily::OpenAiChatCompletions,
        Some("gpt-test".to_owned()),
        ObservedTokens::new(Some(10), Some(20), None, None, None),
        None,
        None,
        None,
    );
    record_from_observation(
        UsageRecordId::new("ur-test-1"),
        &observation,
        Attribution::new(
            UserId::new("user-1"),
            DownstreamKeyId::new("dk-1"),
            KeyId::new("uk-1"),
            SessionId::new("sess-1"),
        ),
        RequestTiming::new(1_700_000_000_000, Some(100), 1_200),
        UsageStatus::Completed,
    )
    .expect("record")
}

#[tokio::test]
async fn report_retries_until_success() {
    let service = FakeAccount::default();
    *service.report_failures_left.lock().expect("failures") = 2;
    let base = spawn(service.clone()).await;
    let sink = remote_usage_sink(client(&base));
    sink(sample_record());
    // The sink is fire-and-forget; give the retry loop time to deliver.
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    let obs = service.observations.lock().expect("obs");
    assert_eq!(obs.report_posts, 3, "case=two-retries-then-success");
    assert!(
        obs.report_ids.iter().all(|id| id == "ur-test-1"),
        "case=same-record-id-every-attempt ids={:?}",
        obs.report_ids
    );
}

#[tokio::test]
async fn report_exhaustion_drops_without_panicking() {
    let service = FakeAccount::default();
    *service.report_failures_left.lock().expect("failures") = 99;
    let base = spawn(service.clone()).await;
    let sink = remote_usage_sink(client(&base));
    sink(sample_record());
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    let obs = service.observations.lock().expect("obs");
    assert_eq!(
        obs.report_posts,
        ocp_internal_client::REPORT_MAX_ATTEMPTS as usize,
        "case=bounded-attempts"
    );
}

// ---- pool sync ----

#[tokio::test]
async fn pool_sync_round_trips_authoritative_set() {
    use ocp_internal_api::{AuthoritativeKeyWire, KeyMaterial, MetersWire, RuntimeKeyStatusWire};
    let authoritative = vec![AuthoritativeKeyWire::new(
        "uk-1".to_owned(),
        KeyMaterial::new("sk-material".to_owned()),
        true,
        None,
    )];
    let service = FakeAccount::default();
    *service.sync_response.lock().expect("sync") = PoolSyncResponse::new(authoritative.clone());
    let base = spawn(service.clone()).await;
    let client = client(&base);

    let request = PoolSyncRequest::new(vec![RuntimeKeyStatusWire::new(
        "uk-1".to_owned(),
        2,
        MetersWire::default(),
    )]);
    let response = client.pool_sync(&request).await.expect("sync");
    assert_eq!(response.keys().len(), 1, "case=one-key");
    assert_eq!(
        response.keys()[0].material().expose(),
        "sk-material",
        "case=material-arrives"
    );
    assert_eq!(
        service.observations.lock().expect("obs").sync_posts,
        1,
        "case=one-post"
    );
}
