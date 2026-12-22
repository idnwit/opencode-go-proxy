// roadmap: RM-A6
//! Tests for the DeepSeek adapter: price-list cost completion through the
//! metering pipeline, the cache hit/miss split, session-header stripping,
//! and meterless usage answers. Wire-transport behavior is covered by the
//! dev2 end-to-end harness; unit coverage here keys on the provider rules of
//! `docs/specs/providers/02-deepseek.md`.

use std::sync::Arc;

use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, ProtocolFamily, SseEvent, Transform, TransformContext,
};
use ocp_pipeline_transforms::EgressMetering;

use crate::DeepSeekUsageExtension;

/// Fixed clock inside a peak window: Monday 2026-12-14T02:00:00Z.
fn peak_clock() -> Arc<dyn Fn() -> u64 + Send + Sync> {
    Arc::new(|| 1_797_206_400 + 2 * 3_600)
}

/// Fixed clock outside every peak window: Monday 2026-12-14T12:00:00Z.
fn offpeak_clock() -> Arc<dyn Fn() -> u64 + Send + Sync> {
    Arc::new(|| 1_797_206_400 + 12 * 3_600)
}

fn metering(clock: Arc<dyn Fn() -> u64 + Send + Sync>) -> EgressMetering {
    EgressMetering::new().with_extension(Arc::new(DeepSeekUsageExtension::with_published_prices(
        clock,
    )))
}

fn downstream_context(protocol: ProtocolFamily) -> TransformContext {
    TransformContext::new(Direction::UpstreamToDownstream, protocol, None)
}

fn sse_frame(raw: &str) -> Frame {
    let mut event: Option<String> = None;
    let mut data_lines: Vec<&str> = Vec::new();
    for line in raw.lines() {
        if let Some(value) = line.strip_prefix("event: ") {
            event = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("data: ") {
            data_lines.push(value);
        }
    }
    Frame::ServerSentEvent(SseEvent::from_raw(
        event,
        data_lines.join("\n").into_bytes(),
        raw.as_bytes().to_vec(),
    ))
}

fn emitted_usage(
    frame: Frame,
    protocol: ProtocolFamily,
    clock: Arc<dyn Fn() -> u64 + Send + Sync>,
) -> ocp_pipeline_core::UsageObservation {
    let mut metering = metering(clock);
    let actions = metering.transform(frame, &downstream_context(protocol));
    let observations: Vec<_> = actions
        .into_iter()
        .filter_map(|a| match a {
            Action::Emit(obs) => Some(obs),
            _ => None,
        })
        .collect();
    assert_eq!(observations.len(), 1, "exactly one observation expected");
    observations.into_iter().next().expect("one observation")
}

#[test]
fn chat_completions_cost_computed_from_price_list_offpeak() {
    // deepseek-flash off-peak: hit 10 × 0.003, miss 32 × 0.15, output 7 × 0.60
    // (per million) = 0.03 + 4.8 + 4.2 micro-dollars → 0.00000903 exact.
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","model":"deepseek-flash","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":42,"completion_tokens":7,"total_tokens":49,"prompt_cache_hit_tokens":10,"prompt_cache_miss_tokens":32,"prompt_tokens_details":{"cached_tokens":10},"completion_tokens_details":{"reasoning_tokens":3}}}

"#;
    let obs = emitted_usage(
        sse_frame(chunk),
        ProtocolFamily::OpenAiChatCompletions,
        offpeak_clock(),
    );
    assert_eq!(
        obs.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.00000903"),
        "exact decimal cost from the price list"
    );
    assert_eq!(obs.input_tokens(), Some(42));
    assert_eq!(obs.cache_read_tokens(), Some(10));
    assert_eq!(obs.reasoning_tokens(), Some(3));
    assert!(obs.billing_source().is_none());
    assert!(obs.allowance().is_none());
}

#[test]
fn peak_hours_double_the_cost() {
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","model":"deepseek-flash","choices":[],"usage":{"prompt_tokens":1000,"completion_tokens":1000,"prompt_cache_hit_tokens":0,"prompt_cache_miss_tokens":1000}}

"#;
    let offpeak = emitted_usage(
        sse_frame(chunk),
        ProtocolFamily::OpenAiChatCompletions,
        offpeak_clock(),
    );
    let peak = emitted_usage(
        sse_frame(chunk),
        ProtocolFamily::OpenAiChatCompletions,
        peak_clock(),
    );
    assert_eq!(
        offpeak.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.00075")
    );
    assert_eq!(
        peak.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.0015"),
        "peak rates are double the off-peak rates"
    );
}

#[test]
fn cache_hit_tokens_fill_when_details_block_absent() {
    // Payload variant carrying only the deepseek-specific top-level split:
    // the neutral extraction never reads it, so the extension fill must land.
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","model":"deepseek-flash","choices":[],"usage":{"prompt_tokens":42,"completion_tokens":7,"prompt_cache_hit_tokens":10,"prompt_cache_miss_tokens":32}}

"#;
    let obs = emitted_usage(
        sse_frame(chunk),
        ProtocolFamily::OpenAiChatCompletions,
        offpeak_clock(),
    );
    assert_eq!(
        obs.cache_read_tokens(),
        Some(10),
        "hit counter fills cache-read when the details block is absent"
    );
    // Cost uses hit=10, miss=32 either way.
    assert_eq!(
        obs.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.00000903")
    );
}

#[test]
fn anthropic_messages_cost_uses_input_plus_cache_read_split() {
    // Anthropic family: input_tokens excludes cache; cache-read bills at hit.
    // flash off-peak: input 42 × 0.15 + cache 10 × 0.003 + output 7 × 0.60
    // per million = 6.3 + 0.03 + 4.2 micro → 0.00001053 exact.
    let event = r#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"input_tokens":42,"output_tokens":7,"cache_read_input_tokens":10,"cache_creation_input_tokens":0}}

"#;
    // message_delta never carries a model field; the request model is the
    // authoritative source per `docs/specs/core/04-metering.md`.
    let mut metering = metering(offpeak_clock());
    metering.set_request_model("deepseek-flash");
    let actions = metering.transform(
        sse_frame(event),
        &downstream_context(ProtocolFamily::AnthropicMessages),
    );
    let observations: Vec<_> = actions
        .into_iter()
        .filter_map(|a| match a {
            Action::Emit(obs) => Some(obs),
            _ => None,
        })
        .collect();
    assert_eq!(observations.len(), 1);
    let obs = &observations[0];
    assert_eq!(
        obs.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.00001053")
    );
}

#[test]
fn unpriced_model_yields_absent_cost_never_guessed() {
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","model":"deepseek-v9-future","choices":[],"usage":{"prompt_tokens":42,"completion_tokens":7,"prompt_cache_hit_tokens":0,"prompt_cache_miss_tokens":42}}

"#;
    let obs = emitted_usage(
        sse_frame(chunk),
        ProtocolFamily::OpenAiChatCompletions,
        offpeak_clock(),
    );
    assert!(
        obs.cost().is_none(),
        "unknown models produce absent cost per the partial-facts rule"
    );
    assert_eq!(obs.input_tokens(), Some(42), "tokens still meter");
}

#[test]
fn non_streaming_body_cost_computed() {
    let body = br#"{"id":"chatcmpl-1","object":"chat.completion","model":"deepseek-v4-pro","choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50,"prompt_cache_hit_tokens":100,"prompt_cache_miss_tokens":0}}"#;
    // v4-pro off-peak, all hits: 100×0.022 + 50×1.98 per million
    // = 2.2 + 99 micro → 0.0001012 exact.
    let obs = emitted_usage(
        Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec())),
        ProtocolFamily::OpenAiChatCompletions,
        offpeak_clock(),
    );
    assert_eq!(obs.cost().map(|c| c.as_decimal_lexeme()), Some("0.0001012"));
}

#[test]
fn adapter_usage_is_meterless() {
    // Meterless keys are never meter-skipped (`docs/specs/core/02-key-pool.md`).
    // Verified here at the contract level: the usage answer carries no layers.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        let config = crate::DeepSeekConfig::new(
            "http://127.0.0.1:1".to_owned(),
            "opencode-go-proxy/0.1".to_owned(),
        )
        .expect("config");
        let client = crate::DeepSeekClient::new(config, crate::PriceList::published()).expect("client");
        let credential = ocp_upstream_contract::UpstreamCredential::new("sk-test".to_owned());
        let usage = crate::client::parse_balance(br#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"110.00"}]}"#).expect("valid balance");
        assert!(usage.availability().expect("availability").available);
        assert_eq!(usage.availability().unwrap().balances, vec![("CNY".to_owned(), "110.00".to_owned())]);
        assert!(usage.rolling().is_none());
        assert!(usage.weekly().is_none());
        assert!(usage.monthly().is_none());
        let free = ocp_upstream_contract::UpstreamClient::free_models(&client, &credential)
            .await
            .expect("free models never fail");
        assert!(free.is_empty(), "deepseek has no free tier");
    });
}

#[test]
fn downstream_paths_map_to_v1less_upstream() {
    assert_eq!(
        crate::client::map_downstream_path("/openai/v1/chat/completions"),
        "/chat/completions"
    );
    assert_eq!(
        crate::client::map_downstream_path("/openai/v1/responses"),
        "/responses"
    );
    assert_eq!(
        crate::client::map_downstream_path("/anthropic/v1/messages"),
        "/anthropic/v1/messages"
    );
    assert_eq!(
        crate::client::map_downstream_path("/openai/v1/models"),
        "/models"
    );
    assert_eq!(
        crate::client::map_downstream_path("/unrecognized/path"),
        "/unrecognized/path",
        "unrecognized paths pass through unchanged"
    );
}

#[test]
fn malformed_balance_never_becomes_available() {
    for body in [
        r#"{}"#,
        r#"{"is_available":"yes","balance_infos":[]}"#,
        r#"{"is_available":true,"balance_infos":[{"currency":"USD","total_balance":"NaN"}]}"#,
    ] {
        assert!(crate::client::parse_balance(body.as_bytes()).is_err());
    }
    let usage =
        crate::client::parse_balance(br#"{"is_available":false,"balance_infos":[]}"#).unwrap();
    assert!(!usage.availability().unwrap().available);
}

#[test]
fn responses_cost_subtracts_cached_input_and_missing_counts_stay_unknown() {
    let body = br#"{"object":"response","model":"deepseek-flash","usage":{"input_tokens":42,"output_tokens":7,"input_tokens_details":{"cached_tokens":10}}}"#;
    let obs = emitted_usage(
        Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec())),
        ProtocolFamily::OpenAiResponses,
        offpeak_clock(),
    );
    assert_eq!(
        obs.cost().map(|cost| cost.as_decimal_lexeme()),
        Some("0.00000903")
    );
    let body = br#"{"object":"chat.completion","model":"deepseek-flash","usage":{"prompt_tokens":42,"prompt_cache_hit_tokens":0}}"#;
    let obs = emitted_usage(
        Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec())),
        ProtocolFamily::OpenAiChatCompletions,
        offpeak_clock(),
    );
    assert!(
        obs.cost().is_none(),
        "missing output count must not become zero cost"
    );
}

#[tokio::test]
async fn requests_identity_encoding_instead_of_the_client_preference() {
    use ocp_upstream_contract::{
        UpstreamClient, UpstreamCredential, UpstreamHeader, UpstreamRequest,
    };
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut reader = BufReader::new(stream);
        let mut encodings = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).await.expect("head line");
            if line.trim().is_empty() {
                break;
            }
            let line = line.trim().to_lowercase();
            if let Some(value) = line.strip_prefix("accept-encoding:") {
                encodings.push(value.trim().to_owned());
            }
        }
        reader
            .get_mut()
            .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n")
            .await
            .expect("respond");
        encodings
    });
    let client = crate::DeepSeekClient::new(
        crate::DeepSeekConfig::new(url, "ocp-test/1.0".to_owned()).expect("config"),
        crate::PriceList::published(),
    )
    .expect("client");
    let request = UpstreamRequest::new(
        "/openai/v1/chat/completions".to_owned(),
        vec![UpstreamHeader::new(
            "Accept-Encoding".to_owned(),
            "gzip, br".to_owned(),
        )],
        Vec::new(),
        "session".to_owned(),
        "agent".to_owned(),
    )
    .expect("request");
    client
        .open_exchange(request, &UpstreamCredential::new("sk-fake".to_owned()))
        .await
        .expect("exchange opens");
    assert_eq!(
        server.await.expect("server"),
        ["identity"],
        "case=identity-only"
    );
}
