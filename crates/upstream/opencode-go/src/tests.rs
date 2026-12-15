//! End-to-end adapter tests against an in-process fake upstream.
//! No real network, per .rules/verification.md rule 6.

use std::sync::Arc;

use ocp_upstream_contract::{
    UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange, UpstreamHeader,
    UpstreamRequest,
};
use tokio::sync::Notify;

use crate::mock::{self, MockServer, Step};
use crate::{OpenCodeGoClient, OpenCodeGoConfig};

fn client_for(server: &MockServer) -> OpenCodeGoClient {
    let config = OpenCodeGoConfig::new(server.base_url(), "ocp-test/1.0".to_string())
        .expect("loopback config is valid");
    OpenCodeGoClient::new(config).expect("client construction succeeds on test platforms")
}

fn credential() -> UpstreamCredential {
    UpstreamCredential::new("oc_sk_test_fake".to_string())
}

fn request(path: &str) -> UpstreamRequest {
    UpstreamRequest::new(
        path.to_string(),
        vec![UpstreamHeader::new(
            "x-custom".to_string(),
            "yes".to_string(),
        )],
        br#"{"input":"hello"}"#.to_vec(),
        "sess-1".to_string(),
        "agent/2.0".to_string(),
    )
    .expect("test request is valid")
}

fn streamed_usage_response() -> String {
    "data: {\"choices\":[]}\n\n".to_string()
}

#[tokio::test]
async fn passes_spec_headers_upstream() {
    let body = streamed_usage_response();
    let server =
        MockServer::spawn(vec![mock::simple_response(200, "text/event-stream", &body)]).await;
    let client = client_for(&server);
    let (head, mut exchange) = client
        .open_exchange(request("/openai/v1/responses"), &credential())
        .await
        .expect("200 exchange opens");
    assert_eq!(head.status(), 200, "case=head_status");
    while exchange.next_chunk().await.expect("chunk").is_some() {}

    let heads = server.requests();
    let captured = heads.first().expect("one request captured").to_lowercase();
    for needle in [
        "authorization: bearer oc_sk_test_fake",
        "x-opencode-session: sess-1",
        "user-agent: ocp-test/1.0 agent/2.0",
        "x-custom: yes",
        "post /openai/v1/responses",
    ] {
        assert!(
            captured.contains(needle),
            "case=header needle={needle} got={captured}"
        );
    }
}

#[tokio::test]
async fn streams_chunks_incrementally() {
    let gate = Arc::new(Notify::new());
    let server = MockServer::spawn(vec![vec![
        mock::chunked_head(200),
        mock::chunk("data: one\n\n"),
        Step::Wait(Arc::clone(&gate)),
        mock::chunk("data: two\n\n"),
        mock::chunk_end(),
    ]])
    .await;
    let client = client_for(&server);
    let (_head, mut exchange) = client
        .open_exchange(request("/openai/v1/responses"), &credential())
        .await
        .expect("exchange opens");

    // The first chunk must arrive before the server releases the second;
    // a buffering client would deadlock here and trip the timeout.
    let first = tokio::time::timeout(mock::TEST_TIMEOUT, exchange.next_chunk())
        .await
        .expect("first chunk arrives before stream completion")
        .expect("first chunk ok");
    assert_eq!(
        first.as_deref(),
        Some(b"data: one\n\n".as_slice()),
        "case=first_chunk"
    );

    gate.notify_one();
    let second = tokio::time::timeout(mock::TEST_TIMEOUT, exchange.next_chunk())
        .await
        .expect("second chunk arrives")
        .expect("second chunk ok");
    assert_eq!(
        second.as_deref(),
        Some(b"data: two\n\n".as_slice()),
        "case=second_chunk"
    );
    let end = exchange.next_chunk().await.expect("end ok");
    assert_eq!(end, None, "case=stream_end");
    assert!(exchange.finished(), "case=finished_flag");
}

#[tokio::test]
async fn classifies_error_statuses() {
    let entitlement =
        r#"{"type":"error","error":{"type":"EntitlementError","message":"no Go subscription"}}"#;
    let cases = [
        (401, "invalid key", UpstreamError::InvalidCredential),
        (403, entitlement, UpstreamError::InvalidCredential),
        (429, "usage limit exhausted", UpstreamError::RateLimited),
        (500, "boom", UpstreamError::ServerError),
        (503, "boom", UpstreamError::ServerError),
    ];
    for (status, body, want) in cases {
        let server = MockServer::spawn(vec![mock::simple_response(
            status,
            "application/json",
            body,
        )])
        .await;
        let client = client_for(&server);
        let result = client
            .open_exchange(request("/openai/v1/responses"), &credential())
            .await;
        assert_eq!(result.err(), Some(want), "case=status_{status}");
    }
}

#[tokio::test]
async fn malformed_error_body_falls_back_to_status() {
    for (status, body, want) in [
        (
            403,
            "<html>cloudflare block</html>",
            UpstreamError::InvalidCredential,
        ),
        (403, "", UpstreamError::InvalidCredential),
        (429, "not json at all", UpstreamError::RateLimited),
    ] {
        let server =
            MockServer::spawn(vec![mock::simple_response(status, "text/html", body)]).await;
        let client = client_for(&server);
        let result = client
            .open_exchange(request("/openai/v1/responses"), &credential())
            .await;
        assert_eq!(result.err(), Some(want), "case=malformed_{status}");
    }
}

#[tokio::test]
async fn passes_through_non_failover_4xx() {
    let server = MockServer::spawn(vec![mock::simple_response(
        400,
        "application/json",
        r#"{"error":"bad"}"#,
    )])
    .await;
    let client = client_for(&server);
    let (head, mut exchange) = client
        .open_exchange(request("/openai/v1/responses"), &credential())
        .await
        .expect("400 passes through for downstream forwarding");
    assert_eq!(head.status(), 400, "case=status");
    let mut body = Vec::new();
    while let Some(chunk) = exchange.next_chunk().await.expect("chunk ok") {
        body.extend_from_slice(&chunk);
    }
    assert_eq!(body, br#"{"error":"bad"}"#, "case=body_passthrough");
}

#[tokio::test]
async fn cancel_releases_stream_promptly() {
    let server = MockServer::spawn(vec![vec![
        mock::chunked_head(200),
        mock::chunk("data: one\n\n"),
        Step::Hang,
    ]])
    .await;
    let client = client_for(&server);
    let (_head, mut exchange) = client
        .open_exchange(request("/openai/v1/responses"), &credential())
        .await
        .expect("exchange opens");
    let first = exchange.next_chunk().await.expect("first chunk ok");
    assert!(first.is_some(), "case=first_chunk");
    let cancelled = tokio::time::timeout(mock::TEST_TIMEOUT, exchange.cancel())
        .await
        .expect("cancel does not hang on a stalled stream");
    assert_eq!(cancelled, Ok(()), "case=cancel_result");
}

#[tokio::test]
async fn unreachable_when_connection_refused() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    drop(listener);
    let config = OpenCodeGoConfig::new(
        format!("http://127.0.0.1:{port}"),
        "ocp-test/1.0".to_string(),
    )
    .expect("loopback config");
    let client = OpenCodeGoClient::new(config).expect("client");
    let result = client
        .open_exchange(request("/openai/v1/responses"), &credential())
        .await;
    assert_eq!(
        result.err(),
        Some(UpstreamError::Unreachable),
        "case=refused"
    );
}

#[tokio::test]
async fn mid_stream_disconnect_is_error() {
    // Server writes one chunk then closes without the terminating chunk.
    let server = MockServer::spawn(vec![vec![
        mock::chunked_head(200),
        mock::chunk("data: partial\n\n"),
    ]])
    .await;
    let client = client_for(&server);
    let (_head, mut exchange) = client
        .open_exchange(request("/openai/v1/responses"), &credential())
        .await
        .expect("exchange opens");
    let first = exchange.next_chunk().await.expect("first chunk ok");
    assert!(first.is_some(), "case=first_chunk");
    let second = exchange.next_chunk().await;
    assert_eq!(
        second.err(),
        Some(UpstreamError::Unreachable),
        "case=mid_stream_drop"
    );
}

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
async fn response_head_strips_hop_by_hop_headers() {
    let server =
        MockServer::spawn(vec![mock::simple_response(200, "text/event-stream", "ok")]).await;
    let client = client_for(&server);
    let (head, mut exchange) = client
        .open_exchange(request("/openai/v1/responses"), &credential())
        .await
        .expect("exchange opens");
    while exchange.next_chunk().await.expect("chunk").is_some() {}
    let names: Vec<String> = head
        .headers()
        .iter()
        .map(|h| h.name().to_ascii_lowercase())
        .collect();
    for hop in ["transfer-encoding", "connection"] {
        assert!(!names.contains(&hop.to_string()), "case=strip_{hop}");
    }
    assert!(
        names.contains(&"content-type".to_string()),
        "case=keep_content_type"
    );
}
