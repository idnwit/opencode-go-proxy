//! End-to-end adapter tests against an in-process fake upstream.
//! No real network, per .rules/verification.md rule 6.

use std::sync::Arc;

use ocp_upstream_contract::{UpstreamClient, UpstreamError, UpstreamExchange, UpstreamRequest};
use tokio::sync::Notify;

use crate::mock::{self, MockServer, Step};
use crate::tests_helpers::{client_for, credential, request, streamed_usage_response};
use crate::{OpenCodeGoClient, OpenCodeGoConfig};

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
async fn requests_identity_encoding_instead_of_the_client_preference() {
    let server =
        MockServer::spawn(vec![mock::simple_response(200, "application/json", "{}")]).await;
    let request = UpstreamRequest::new(
        "/openai/v1/responses".to_string(),
        vec![ocp_upstream_contract::UpstreamHeader::new(
            "Accept-Encoding".to_string(),
            "gzip, br".to_string(),
        )],
        b"{}".to_vec(),
        "sess-1".to_string(),
        "agent/2.0".to_string(),
    )
    .expect("valid request");
    client_for(&server)
        .open_exchange(request, &credential())
        .await
        .expect("exchange opens");
    let head = server.requests()[0].to_lowercase();
    let sent: Vec<_> = head
        .lines()
        .filter(|line| line.starts_with("accept-encoding:"))
        .collect();
    assert_eq!(sent, ["accept-encoding: identity"], "case=identity-only");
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

    // Cancellation is behavior, not just a local state flip: the upstream
    // connection itself must die, which the fake server observes as EOF.
    tokio::time::timeout(mock::TEST_TIMEOUT, async {
        while server.disconnects() == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("server observes the upstream connection closing after cancel");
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
        Some(UpstreamError::MalformedResponse),
        "case=mid_stream_drop: body errors are response errors, never key failures"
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

#[tokio::test]
async fn stalled_error_body_still_classifies_promptly() {
    // A 429 whose body never arrives must not hang failover: classification
    // keys on the status code and the read is time-bounded.
    let head = "HTTP/1.1 429 X\r\ncontent-type: application/json\r\ncontent-length: 1024\r\n\r\n";
    let server = MockServer::spawn(vec![vec![
        Step::Write(head.as_bytes().to_vec()),
        Step::Hang,
    ]])
    .await;
    let client = client_for(&server);
    let result = tokio::time::timeout(
        mock::TEST_TIMEOUT + std::time::Duration::from_secs(6),
        async {
            client
                .open_exchange(request("/openai/v1/responses"), &credential())
                .await
        },
    )
    .await
    .expect("stalled error body cannot hang the exchange");
    assert_eq!(
        result.err(),
        Some(UpstreamError::RateLimited),
        "case=stalled_429_body"
    );
}

#[tokio::test]
async fn request_body_passes_through_byte_identical() {
    let body = streamed_usage_response();
    let server =
        MockServer::spawn(vec![mock::simple_response(200, "text/event-stream", &body)]).await;
    let client = client_for(&server);
    // Binary payload: non-UTF8 bytes, NULs, and CRLF sequences must survive
    // the pass-through untouched.
    let binary_body: Vec<u8> = (0u8..=255).chain(b"\r\n\x00\xff".iter().copied()).collect();
    let request = UpstreamRequest::new(
        "/openai/v1/responses".to_string(),
        vec![],
        binary_body.clone(),
        "sess-1".to_string(),
        "agent/2.0".to_string(),
    )
    .expect("test request is valid");
    let (_head, mut exchange) = client
        .open_exchange(request, &credential())
        .await
        .expect("exchange opens");
    while exchange.next_chunk().await.expect("chunk").is_some() {}

    let bodies = server.bodies();
    assert_eq!(bodies.len(), 1, "case=one_request");
    assert_eq!(
        bodies.first(),
        Some(&binary_body),
        "case=byte_identical_body"
    );
}

#[tokio::test]
async fn response_head_strips_connection_nominated_headers() {
    // RFC 9110 7.6.1: headers nominated by the connection header are
    // hop-by-hop and must not reach the downstream.
    let head = "HTTP/1.1 200 X\r\ncontent-type: text/event-stream\r\ncontent-length: 2\r\nconnection: x-nominated, X-Second\r\nx-nominated: evil\r\nx-second: evil\r\nproxy-connection: keep-alive\r\nx-end-to-end: keep\r\n\r\nok";
    let server = MockServer::spawn(vec![vec![Step::Write(head.as_bytes().to_vec())]]).await;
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
    for stripped in ["x-nominated", "x-second", "connection", "proxy-connection"] {
        assert!(
            !names.contains(&stripped.to_string()),
            "case=strip_{stripped}"
        );
    }
    assert!(
        names.contains(&"x-end-to-end".to_string()),
        "case=keep_end_to_end"
    );
}
