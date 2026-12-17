//! Meter-endpoint adapter tests (`/v1/models`, `/v1/usage`) against the
//! in-process fake upstream.

use ocp_upstream_contract::{UpstreamClient, UpstreamError};

use crate::mock::{self, MockServer};
use crate::tests_helpers::{client_for, credential};

#[tokio::test]
async fn model_catalog_passes_bytes_through() {
    // Realistic models.dev v2 shape per docs/specs/providers/01-opencode-go.md.
    let fixture = r#"{"models":{"claude-sonnet-4-5":{"api":"anthropic","capabilities":{"tools":true,"reasoning_effort":["low","medium","high","max"]},"limit":{"context":200000,"output":64000},"cost":{"text":{"input":{"price":3.0,"cache":{"read":0.3,"write":3.75}},"output":{"price":15.0}}},"modalities":["text","image"]},"deepseek-v4":{"api":"openai","capabilities":{"tools":true,"reasoning_effort":["low","high"]},"limit":{"context":128000,"output":8192},"cost":{"text":{"input":{"price":0.27,"cache":{"read":0.07,"write":0.27}},"output":{"price":1.1}}},"modalities":["text"]}}}"#;
    let server = MockServer::spawn(vec![mock::simple_response(
        200,
        "application/json",
        fixture,
    )])
    .await;
    let client = client_for(&server);
    let catalog = client
        .model_catalog(&credential())
        .await
        .expect("catalog ok");
    assert_eq!(
        catalog.as_bytes(),
        fixture.as_bytes(),
        "case=byte_identical"
    );
}

#[tokio::test]
async fn model_catalog_rejects_non_json_payload() {
    let server = MockServer::spawn(vec![mock::simple_response(
        200,
        "text/html",
        "<html>oops</html>",
    )])
    .await;
    let client = client_for(&server);
    let result = client.model_catalog(&credential()).await;
    assert_eq!(
        result.err(),
        Some(UpstreamError::MalformedResponse),
        "case=non_json"
    );
}

#[tokio::test]
async fn usage_parses_spec_fixture() {
    // Shape copied from docs/specs/providers/01-opencode-go.md ("Quota meters").
    let fixture = r#"{
      "usage": {
        "rolling": { "status": "ok", "percent": 30, "resetsAt": "2026-11-21T15:00:00.000Z" },
        "weekly": { "status": "rate-limited", "percent": 100, "resetsAt": "2026-11-23T00:00:00.000Z" },
        "monthly": { "status": "ok", "percent": 50, "resetsAt": "2026-12-01T00:00:00.000Z" }
      }
    }"#;
    let server = MockServer::spawn(vec![mock::simple_response(
        200,
        "application/json",
        fixture,
    )])
    .await;
    let client = client_for(&server);
    let usage = client.usage(&credential()).await.expect("usage parses");

    let rolling = usage.rolling().expect("rolling present");
    assert!(!rolling.rate_limited(), "case=rolling_status");
    assert_eq!(rolling.percent(), 30, "case=rolling_percent");
    assert_eq!(
        rolling.resets_at_unix(),
        1_795_273_200,
        "case=rolling_reset"
    );

    let weekly = usage.weekly().expect("weekly present");
    assert!(weekly.rate_limited(), "case=weekly_status");
    assert_eq!(weekly.percent(), 100, "case=weekly_percent");
    assert_eq!(weekly.resets_at_unix(), 1_795_392_000, "case=weekly_reset");

    let monthly = usage.monthly().expect("monthly present");
    assert_eq!(
        monthly.resets_at_unix(),
        1_796_083_200,
        "case=monthly_reset"
    );
}

#[tokio::test]
async fn usage_rejects_malformed_meters() {
    for (name, fixture) in [
        (
            "unknown_status",
            r#"{"usage":{"rolling":{"status":"weird","percent":30,"resetsAt":"2026-11-21T15:00:00.000Z"}}}"#,
        ),
        (
            "bad_timestamp",
            r#"{"usage":{"rolling":{"status":"ok","percent":30,"resetsAt":"soon"}}}"#,
        ),
        ("not_json", "garbage"),
    ] {
        let server = MockServer::spawn(vec![mock::simple_response(
            200,
            "application/json",
            fixture,
        )])
        .await;
        let client = client_for(&server);
        let result = client.usage(&credential()).await;
        assert_eq!(
            result.err(),
            Some(UpstreamError::MalformedResponse),
            "case={name}"
        );
    }
}

#[tokio::test]
async fn usage_error_statuses_classify() {
    let server =
        MockServer::spawn(vec![mock::simple_response(401, "application/json", "{}")]).await;
    let client = client_for(&server);
    let result = client.usage(&credential()).await;
    assert_eq!(
        result.err(),
        Some(UpstreamError::InvalidCredential),
        "case=usage_401"
    );
}

#[tokio::test]
async fn oversized_catalog_body_is_rejected() {
    // Successful meter-endpoint bodies are byte-bounded: a hostile upstream
    // must not buffer unboundedly in proxy memory.
    let body = "x".repeat(4 * 1024 * 1024 + 1);
    let server =
        MockServer::spawn(vec![mock::simple_response(200, "application/json", &body)]).await;
    let client = client_for(&server);
    let result = client.model_catalog(&credential()).await;
    assert_eq!(
        result.err(),
        Some(UpstreamError::MalformedResponse),
        "case=oversized_catalog"
    );
}

#[tokio::test]
async fn oversized_usage_body_is_rejected() {
    let body = "x".repeat(4 * 1024 * 1024 + 1);
    let server =
        MockServer::spawn(vec![mock::simple_response(200, "application/json", &body)]).await;
    let client = client_for(&server);
    let result = client.usage(&credential()).await;
    assert_eq!(
        result.err(),
        Some(UpstreamError::MalformedResponse),
        "case=oversized_usage"
    );
}

#[tokio::test]
async fn free_models_extracts_zero_cost_models_from_catalog() {
    let fixture = r#"{"data":[{"id":"free-model","cost":{"text":{"input":{"price":0},"output":{"price":0}}}},{"id":"paid-model","cost":{"text":{"input":{"price":1.0},"output":{"price":2.0}}}}]}"#;
    let server = MockServer::spawn(vec![mock::simple_response(
        200,
        "application/json",
        fixture,
    )])
    .await;
    let client = client_for(&server);
    let free = client
        .free_models(&credential())
        .await
        .expect("free_models ok");
    assert_eq!(
        free,
        std::collections::HashSet::from(["free-model".to_string()]),
        "case=free_models_endpoint"
    );
}
