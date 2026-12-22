use ocp_mock_local_openai::MockLocalOpenAi;
use ocp_upstream_contract::{
    UpstreamClient, UpstreamCredential, UpstreamExchange, UpstreamHeader, UpstreamRequest,
};

fn client(base_url: &str) -> crate::LocalOpenAiClient {
    crate::LocalOpenAiClient::new(
        crate::LocalOpenAiConfig::new(base_url.to_owned(), "proxy-test".to_owned())
            .expect("config"),
    )
    .expect("client")
}

fn credential() -> UpstreamCredential {
    UpstreamCredential::new("placeholder-secret".to_owned())
}

fn request(path: &str, body: &[u8]) -> UpstreamRequest {
    UpstreamRequest::new(
        path.to_owned(),
        vec![
            UpstreamHeader::new("authorization".to_owned(), "Bearer downstream".to_owned()),
            UpstreamHeader::new("x-api-key".to_owned(), "downstream".to_owned()),
            UpstreamHeader::new("x-opencode-session".to_owned(), "session".to_owned()),
            UpstreamHeader::new("content-type".to_owned(), "application/json".to_owned()),
        ],
        body.to_vec(),
        "session".to_owned(),
        "client-agent".to_owned(),
    )
    .expect("request")
}

async fn collect(mut exchange: crate::LocalOpenAiExchange) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(chunk) = exchange.next_chunk().await.expect("chunk") {
        out.extend_from_slice(&chunk);
    }
    out
}

#[test]
fn paths_map_all_inference_families_to_native_chat_completions() {
    assert_eq!(
        crate::client::map_downstream_path("/openai/v1/chat/completions"),
        "/v1/chat/completions"
    );
    assert_eq!(
        crate::client::map_downstream_path("/openai/v1/responses"),
        "/v1/chat/completions"
    );
    assert_eq!(
        crate::client::map_downstream_path("/anthropic/v1/messages"),
        "/v1/chat/completions"
    );
    assert_eq!(
        crate::client::map_downstream_path("/openai/v1/models"),
        "/v1/models"
    );
}

#[tokio::test]
async fn anthropic_stream_translates_and_never_leaks_credentials() {
    let mock = MockLocalOpenAi::spawn_on("127.0.0.1:0").await;
    let client = client(mock.url());
    let body = br#"{"model":"local-model","max_tokens":100,"stream":true,"stop_sequences":["</block>"],"messages":[{"role":"user","content":"hi"}]}"#;
    let (head, exchange) = client
        .open_exchange(request("/anthropic/v1/messages", body), &credential())
        .await
        .expect("exchange opens");
    assert_eq!(head.status(), 200);
    let bytes = collect(exchange).await;
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.contains("event: message_start"));
    assert!(text.contains("event: content_block_delta"));
    assert!(text.contains("event: message_delta"));
    assert!(text.contains("event: message_stop"));
    assert!(!text.contains("data: [DONE]"));

    let captures = mock.captures();
    assert_eq!(captures.len(), 1);
    let capture = &captures[0];
    assert_eq!(capture.path, "/v1/chat/completions");
    assert!(capture.authorization.is_none());
    assert!(capture.header("x-api-key").is_none());
    assert!(capture.header("x-opencode-session").is_none());
    assert_eq!(
        capture.header("user-agent"),
        Some("proxy-test client-agent")
    );
    let upstream_body: serde_json::Value = serde_json::from_slice(&capture.body).expect("json");
    assert_eq!(upstream_body["messages"][0]["content"], "hi");
    assert_eq!(upstream_body["stop"][0], "</block>");
    assert!(upstream_body.get("stop_sequences").is_none());
    assert_eq!(upstream_body["stream_options"]["include_usage"], true);
}

#[tokio::test]
async fn responses_nonstream_translates_response_and_usage() {
    let mock = MockLocalOpenAi::spawn_on("127.0.0.1:0").await;
    let client = client(mock.url());
    let body = br#"{"model":"local-model","input":"hi","max_output_tokens":20,"stop":"end"}"#;
    let (head, exchange) = client
        .open_exchange(request("/openai/v1/responses", body), &credential())
        .await
        .expect("exchange opens");
    assert_eq!(head.status(), 200);
    let bytes = collect(exchange).await;
    let response: serde_json::Value = serde_json::from_slice(&bytes).expect("responses json");
    assert_eq!(response["object"], "response");
    assert_eq!(response["output_text"], "hello");
    assert_eq!(response["usage"]["input_tokens"], 42);
    assert_eq!(
        response["usage"]["input_tokens_details"]["cached_tokens"],
        10
    );
    let captures = mock.captures();
    let upstream_body: serde_json::Value =
        serde_json::from_slice(&captures[0].body).expect("upstream json");
    assert_eq!(upstream_body["stop"], "end");
}

#[tokio::test]
async fn invalid_translation_rejects_before_any_upstream_call() {
    let mock = MockLocalOpenAi::spawn_on("127.0.0.1:0").await;
    let client = client(mock.url());
    let (head, exchange) = client
        .open_exchange(
            request("/anthropic/v1/messages", br#"{"model":"x"}"#),
            &credential(),
        )
        .await
        .expect("exchange opens");
    assert_eq!(head.status(), 400);
    let bytes = collect(exchange).await;
    let body: serde_json::Value = serde_json::from_slice(&bytes).expect("error json");
    assert_eq!(body["type"], "error");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("message")
            .contains("cannot be translated")
    );
    assert!(mock.captures().is_empty(), "no upstream connection opened");
}

#[tokio::test]
async fn anthropic_upstream_error_gets_error_envelope_without_stale_length() {
    let mock = MockLocalOpenAi::spawn_on("127.0.0.1:0").await;
    let client = client(mock.url());
    let body =
        br#"{"model":"missing","max_tokens":100,"messages":[{"role":"user","content":"hi"}]}"#;
    let (head, exchange) = client
        .open_exchange(request("/anthropic/v1/messages", body), &credential())
        .await
        .expect("exchange opens");
    assert_eq!(head.status(), 404);
    assert!(
        head.headers()
            .iter()
            .all(|header| !header.name().eq_ignore_ascii_case("content-length")),
        "translated bodies never carry the upstream byte length"
    );
    let bytes = collect(exchange).await;
    let error: serde_json::Value = serde_json::from_slice(&bytes).expect("error json");
    assert_eq!(error["type"], "error");
    assert_eq!(error["error"]["message"], "unknown model");
}

#[tokio::test]
async fn usage_is_meterless_and_catalog_prices_stay_absent() {
    let mock = MockLocalOpenAi::spawn_on("127.0.0.1:0").await;
    let client = client(mock.url());
    let usage = client.usage(&credential()).await.expect("usage");
    assert!(usage.rolling().is_none());
    assert!(usage.weekly().is_none());
    assert!(usage.monthly().is_none());
    assert!(usage.availability().is_none());
    let catalog = client.model_catalog(&credential()).await.expect("catalog");
    let priced = client.priced_models(&credential(), catalog.as_bytes());
    assert_eq!(priced.len(), 1);
    assert!(priced[0].pricing().is_none());
    assert!(
        client
            .free_models(&credential())
            .await
            .expect("free")
            .is_empty()
    );
}

#[tokio::test]
async fn requests_identity_encoding_instead_of_the_client_preference() {
    let mock = MockLocalOpenAi::spawn_on("127.0.0.1:0").await;
    let request = UpstreamRequest::new(
        "/openai/v1/chat/completions".to_owned(),
        vec![UpstreamHeader::new(
            "Accept-Encoding".to_owned(),
            "gzip, br".to_owned(),
        )],
        br#"{"model":"local-model","messages":[]}"#.to_vec(),
        "session".to_owned(),
        "client-agent".to_owned(),
    )
    .expect("request");
    client(mock.url())
        .open_exchange(request, &credential())
        .await
        .expect("exchange opens");
    let captures = mock.captures();
    let sent: Vec<_> = captures[0]
        .headers
        .iter()
        .filter(|(name, _)| name == "accept-encoding")
        .map(|(_, value)| value.as_str())
        .collect();
    assert_eq!(sent, ["identity"], "case=identity-only");
}
