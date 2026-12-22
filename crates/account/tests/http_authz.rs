//! Service-token authorization tests.
//!
//! Kept separate from `http.rs` so both integration test files stay below the
//! workspace file-size ceiling.

use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use ocp_account::{AccountCore, ServiceToken, proxy_router};
use ocp_storage_inmem::InMemoryStorage;
use serde_json::json;
use tower::ServiceExt;

const NOW: u64 = 1_700_100_000;
const TOKEN: &str = "test-service-token-of-32-characters-or-more!";

fn core(storage: InMemoryStorage) -> Arc<AccountCore<InMemoryStorage>> {
    Arc::new(AccountCore::new(storage, Arc::new(|| NOW)))
}

async fn call(router: &axum::Router, request: Request<Body>) -> (StatusCode, Bytes) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, body)
}

#[tokio::test]
async fn proxy_token_scheme_is_case_insensitive_and_required() {
    let router = proxy_router(
        ServiceToken::new(TOKEN).unwrap(),
        core(InMemoryStorage::new()),
    );
    let body = json!({"key_hash": "0".repeat(64), "model": "muse-large"});
    for (scheme, case) in [("bearer", "lowercase"), ("BEARER", "uppercase")] {
        let request = Request::builder()
            .method("POST")
            .uri("/proxy/auth/validate")
            .header("authorization", format!("{scheme} {TOKEN}"))
            .header("content-type", "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let (status, _) = call(&router, request).await;
        assert_eq!(status, StatusCode::OK, "case={case}");
    }
    let request = Request::builder()
        .method("POST")
        .uri("/proxy/auth/validate")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let (status, _) = call(&router, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "case=missing");
}

#[tokio::test]
async fn short_service_tokens_are_rejected_by_type() {
    assert!(ServiceToken::new("too-short").is_err(), "case=short");
    assert!(ServiceToken::new(TOKEN).is_ok(), "case=valid");
}
