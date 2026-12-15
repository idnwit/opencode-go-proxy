//! Tests for the egress metering transform.
//!
//! Fixtures are shaped on the opencode-go wire shapes documented in
//! `docs/specs/providers/01-opencode-go.md`: usage carries the `opencode`
//! extension with `cost`, `billing_source`, `allowance`, and a normalized
//! `tokens` block. Credentials in fixtures are fake.

use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, HeaderBlock, ProtocolFamily, SseEvent, Transform,
    TransformContext,
};

use crate::EgressMetering;

fn downstream_context(protocol: ProtocolFamily) -> TransformContext {
    TransformContext::new(Direction::UpstreamToDownstream, protocol, None, None)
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

fn split_actions(actions: Vec<Action>) -> (Vec<Vec<u8>>, Vec<ocp_pipeline_core::UsageObservation>) {
    let mut forwarded = Vec::new();
    let mut emitted = Vec::new();
    for action in actions {
        match action {
            Action::Forward(frame) | Action::Replace(frame) => {
                forwarded.push(frame.as_bytes().to_vec())
            }
            Action::Emit(observation) => emitted.push(observation),
            Action::Drop => {}
        }
    }
    (forwarded, emitted)
}

const ANTHROPIC_MESSAGE_DELTA: &str = r#"event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"input_tokens":1541,"output_tokens":87,"cache_read_input_tokens":1200,"cache_creation_input_tokens":341,"opencode":{"cost":0.00234100,"billing_source":"go","allowance":87,"list_cost":0.00468200,"tokens":{"input":1541,"output":87,"cache_read":1200,"cache_write_5m":341,"cache_write_1h":0}}}}

"#;

const ANTHROPIC_MESSAGE_START: &str = r#"event: message_start
data: {"type":"message_start","message":{"id":"msg_fake01","type":"message","role":"assistant","model":"muse-large","usage":{"input_tokens":1541,"output_tokens":1}}}

"#;

const RESPONSES_COMPLETED: &str = r#"event: response.completed
data: {"type":"response.completed","response":{"id":"resp_fake02","object":"response","model":"muse-large","status":"completed","usage":{"input_tokens":832,"output_tokens":120,"total_tokens":952,"output_tokens_details":{"reasoning_tokens":42},"input_tokens_details":{"cached_tokens":512},"opencode":{"cost":0.00120450,"billing_source":"go-plus","allowance":120,"tokens":{"input":832,"output":120,"reasoning":42,"cache_read":512,"cache_write_5m":0,"cache_write_1h":0}}}}}

"#;

const CHAT_COMPLETIONS_USAGE_CHUNK: &str = r#"data: {"id":"chatcmpl-fake03","object":"chat.completion.chunk","created":1766000000,"model":"deepseek-v4","choices":[],"usage":{"prompt_tokens":2100,"completion_tokens":256,"total_tokens":2356,"completion_tokens_details":{"reasoning_tokens":128},"prompt_tokens_details":{"cached_tokens":1024},"opencode":{"cost":0.00098765,"billing_source":"balance","allowance":256,"tokens":{"input":2100,"output":256,"reasoning":128,"cache_read":1024,"cache_write_5m":0,"cache_write_1h":0}}}}

"#;

#[test]
fn anthropic_message_delta_yields_usage_observation() {
    let mut metering = EgressMetering::new();
    let frame = sse_frame(ANTHROPIC_MESSAGE_DELTA);
    let raw = frame.as_bytes().to_vec();
    let actions = metering.transform(
        frame,
        &downstream_context(ProtocolFamily::AnthropicMessages),
    );
    let (forwarded, emitted) = split_actions(actions);
    assert_eq!(
        forwarded,
        vec![raw],
        "forwarded bytes must be byte-identical"
    );
    assert_eq!(emitted.len(), 1);
    let obs = &emitted[0];
    assert_eq!(obs.input_tokens(), Some(1541));
    assert_eq!(obs.output_tokens(), Some(87));
    assert_eq!(obs.cache_read_tokens(), Some(1200));
    assert_eq!(obs.cache_write_tokens(), Some(341));
    assert_eq!(
        obs.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.00234100"),
        "cost lexeme must be exact"
    );
    assert_eq!(obs.billing_source(), Some("go"));
    assert_eq!(obs.allowance(), Some(87));
}

#[test]
fn responses_completed_yields_usage_observation() {
    let mut metering = EgressMetering::new();
    let frame = sse_frame(RESPONSES_COMPLETED);
    let actions = metering.transform(frame, &downstream_context(ProtocolFamily::OpenAiResponses));
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    let obs = &emitted[0];
    assert_eq!(obs.input_tokens(), Some(832));
    assert_eq!(obs.output_tokens(), Some(120));
    assert_eq!(obs.reasoning_tokens(), Some(42));
    assert_eq!(obs.cache_read_tokens(), Some(512));
    assert_eq!(obs.model(), Some("muse-large"));
    assert_eq!(
        obs.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.00120450")
    );
    assert_eq!(obs.billing_source(), Some("go-plus"));
}

#[test]
fn chat_completions_final_usage_chunk_yields_observation() {
    let mut metering = EgressMetering::new();
    let frame = sse_frame(CHAT_COMPLETIONS_USAGE_CHUNK);
    let actions = metering.transform(
        frame,
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    let obs = &emitted[0];
    assert_eq!(obs.input_tokens(), Some(2100));
    assert_eq!(obs.output_tokens(), Some(256));
    assert_eq!(obs.reasoning_tokens(), Some(128));
    assert_eq!(obs.cache_read_tokens(), Some(1024));
    assert_eq!(obs.model(), Some("deepseek-v4"));
}

#[test]
fn unrecognized_events_forward_byte_identical_with_no_observation() {
    let cases: &[&str] = &[
        ": keepalive comment\n\n",
        "event: ping\ndata: {\"type\":\"ping\"}\n\n",
        "data: [DONE]\n\n",
        "total garbage without fields\n\n",
        "data: {not valid json at all\n\n",
        "data: \n\n",
        "\x00\x7f binary nonsense\n\n",
    ];
    for protocol in [
        ProtocolFamily::AnthropicMessages,
        ProtocolFamily::OpenAiResponses,
        ProtocolFamily::OpenAiChatCompletions,
    ] {
        for case in cases {
            let frame = sse_frame(case);
            let raw = frame.as_bytes().to_vec();
            let mut metering = EgressMetering::new();
            let actions = metering.transform(frame, &downstream_context(protocol));
            let (forwarded, emitted) = split_actions(actions);
            assert_eq!(forwarded, vec![raw], "protocol={protocol:?} case={case:?}");
            assert!(emitted.is_empty(), "protocol={protocol:?} case={case:?}");
        }
    }
}

#[test]
fn non_usage_events_emit_nothing() {
    let mut metering = EgressMetering::new();
    let frame = sse_frame(ANTHROPIC_MESSAGE_START);
    let actions = metering.transform(
        frame,
        &downstream_context(ProtocolFamily::AnthropicMessages),
    );
    let (_, emitted) = split_actions(actions);
    assert!(
        emitted.is_empty(),
        "message_start is not a metering extraction point"
    );
    assert!(!metering.seen_terminal_usage());
}

#[test]
fn intermediate_chat_chunks_with_null_usage_emit_nothing() {
    let mut metering = EgressMetering::new();
    let chunk = r#"data: {"id":"chatcmpl-fake03","object":"chat.completion.chunk","model":"deepseek-v4","choices":[{"index":0,"delta":{"content":"Hello"},"finish_reason":null}],"usage":null}

"#;
    let actions = metering.transform(
        sse_frame(chunk),
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert!(emitted.is_empty());
}

#[test]
fn terminal_usage_is_observed_at_most_once_per_stream() {
    let mut metering = EgressMetering::new();
    let context = downstream_context(ProtocolFamily::AnthropicMessages);
    let (_, first) =
        split_actions(metering.transform(sse_frame(ANTHROPIC_MESSAGE_DELTA), &context));
    assert_eq!(first.len(), 1);
    assert!(metering.seen_terminal_usage());
    let (_, second) =
        split_actions(metering.transform(sse_frame(ANTHROPIC_MESSAGE_DELTA), &context));
    assert!(
        second.is_empty(),
        "duplicate terminal usage must not double-count"
    );
}

#[test]
fn non_streaming_bodies_yield_observations() {
    type BodyCase = (&'static [u8], ProtocolFamily, Option<u64>, Option<u64>);
    let cases: &[BodyCase] = &[
        (
            br#"{"id":"chatcmpl-fake04","object":"chat.completion","model":"deepseek-v4","choices":[],"usage":{"prompt_tokens":50,"completion_tokens":17,"total_tokens":67,"opencode":{"cost":0.00001234,"billing_source":"free","tokens":{"input":50,"output":17}}}}"#,
            ProtocolFamily::OpenAiChatCompletions,
            Some(50),
            Some(17),
        ),
        (
            br#"{"id":"resp_fake05","object":"response","model":"muse-large","usage":{"input_tokens":77,"output_tokens":33,"opencode":{"cost":0.00055555,"billing_source":"go","tokens":{"input":77,"output":33}}}}"#,
            ProtocolFamily::OpenAiResponses,
            Some(77),
            Some(33),
        ),
        (
            br#"{"id":"msg_fake06","type":"message","role":"assistant","model":"muse-large","usage":{"input_tokens":91,"output_tokens":40,"opencode":{"cost":0.00077777,"billing_source":"byok","tokens":{"input":91,"output":40}}}}"#,
            ProtocolFamily::AnthropicMessages,
            Some(91),
            Some(40),
        ),
    ];
    for (body, protocol, want_input, want_output) in cases {
        let mut metering = EgressMetering::new();
        let frame = Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec()));
        let raw = frame.as_bytes().to_vec();
        let actions = metering.transform(frame, &downstream_context(*protocol));
        let (forwarded, emitted) = split_actions(actions);
        assert_eq!(forwarded, vec![raw], "protocol={protocol:?} byte-identical");
        assert_eq!(emitted.len(), 1, "protocol={protocol:?}");
        assert_eq!(
            emitted[0].input_tokens(),
            *want_input,
            "protocol={protocol:?}"
        );
        assert_eq!(
            emitted[0].output_tokens(),
            *want_output,
            "protocol={protocol:?}"
        );
    }
}

#[test]
fn partial_or_wrong_shape_bodies_emit_nothing() {
    let cases: &[(&[u8], ProtocolFamily)] = &[
        (
            br#"{"id":"chatcmpl","object":"chat.completion","usage":{"prompt_to"#,
            ProtocolFamily::OpenAiChatCompletions,
        ),
        (
            br#"{"object":"chat.completion","usage":null}"#,
            ProtocolFamily::OpenAiChatCompletions,
        ),
        (br#"{"type":"message"}"#, ProtocolFamily::AnthropicMessages),
        (b"not json at all", ProtocolFamily::OpenAiResponses),
    ];
    for (body, protocol) in cases {
        let mut metering = EgressMetering::new();
        let frame = Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec()));
        let actions = metering.transform(frame, &downstream_context(*protocol));
        let (_, emitted) = split_actions(actions);
        assert!(emitted.is_empty(), "protocol={protocol:?} body={body:?}");
    }
}

#[test]
fn headers_frames_forward_without_observation() {
    let mut metering = EgressMetering::new();
    let frame = Frame::Headers(HeaderBlock::from_bytes(b"HTTP/1.1 200 OK\r\n\r\n".to_vec()));
    let actions = metering.transform(frame, &downstream_context(ProtocolFamily::OpenAiResponses));
    let (forwarded, emitted) = split_actions(actions);
    assert_eq!(forwarded.len(), 1);
    assert!(emitted.is_empty());
}

#[test]
fn upstream_direction_frames_are_not_observed() {
    let mut metering = EgressMetering::new();
    let context = TransformContext::new(
        Direction::DownstreamToUpstream,
        ProtocolFamily::AnthropicMessages,
        None,
        None,
    );
    let actions = metering.transform(sse_frame(ANTHROPIC_MESSAGE_DELTA), &context);
    let (_, emitted) = split_actions(actions);
    assert!(emitted.is_empty());
}

#[test]
fn opencode_tokens_fill_gaps_when_native_fields_absent() {
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","choices":[],"usage":{"opencode":{"cost":0.00000100,"billing_source":"go","tokens":{"input":11,"output":22,"reasoning":5,"cache_read":3,"cache_write_5m":4,"cache_write_1h":6}}}}

"#;
    let mut metering = EgressMetering::new();
    let actions = metering.transform(
        sse_frame(chunk),
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    let obs = &emitted[0];
    assert_eq!(obs.input_tokens(), Some(11));
    assert_eq!(obs.output_tokens(), Some(22));
    assert_eq!(obs.reasoning_tokens(), Some(5));
    assert_eq!(obs.cache_read_tokens(), Some(3));
    assert_eq!(obs.cache_write_tokens(), Some(10), "write_5m + write_1h");
}

#[test]
fn absent_cost_yields_tokens_only_observation() {
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":10,"completion_tokens":5}}

"#;
    let mut metering = EgressMetering::new();
    let actions = metering.transform(
        sse_frame(chunk),
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    assert!(emitted[0].cost().is_none());
    assert!(emitted[0].billing_source().is_none());
    assert_eq!(emitted[0].input_tokens(), Some(10));
}

#[test]
fn cost_lexeme_is_never_reformatted() {
    for lexeme in ["0.10", "1e-5", "0.000000001"] {
        let chunk = format!(
            "data: {{\"id\":\"x\",\"object\":\"chat.completion.chunk\",\"choices\":[],\"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1,\"opencode\":{{\"cost\":{lexeme}}}}}}}\n\n"
        );
        let mut metering = EgressMetering::new();
        let actions = metering.transform(
            sse_frame(&chunk),
            &downstream_context(ProtocolFamily::OpenAiChatCompletions),
        );
        let (_, emitted) = split_actions(actions);
        assert_eq!(emitted.len(), 1, "lexeme={lexeme}");
        assert_eq!(
            emitted[0].cost().map(|c| c.as_decimal_lexeme()),
            Some(lexeme),
            "lexeme={lexeme} must survive byte-exact"
        );
    }
}
