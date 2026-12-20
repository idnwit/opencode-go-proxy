//! End-to-end tests of the opencode-go usage extension through the metering
//! transform, moved from `crates/pipeline/transforms` when the extraction
//! split landed (`docs/architecture/07-provider-plugging.md`): provider-neutral
//! extraction mechanics are tested in the pipeline crate; everything asserting
//! `usage.opencode` cost, billing, allowance, or normalized-token behavior
//! lives here with the extension under test.
//!
//! Fixtures are shaped on the opencode-go wire shapes documented in
//! `docs/specs/providers/01-opencode-go.md`. Credentials in fixtures are fake.

use std::sync::Arc;

use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, HeaderBlock, ProtocolFamily, SseEvent, Transform,
    TransformContext,
};
use ocp_pipeline_transforms::EgressMetering;

use crate::OpenCodeGoUsageExtension;

fn metering() -> EgressMetering {
    EgressMetering::new().with_extension(Arc::new(OpenCodeGoUsageExtension))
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

const RESPONSES_COMPLETED: &str = r#"event: response.completed
data: {"type":"response.completed","response":{"id":"resp_fake02","object":"response","model":"muse-large","status":"completed","usage":{"input_tokens":832,"output_tokens":120,"total_tokens":952,"output_tokens_details":{"reasoning_tokens":42},"input_tokens_details":{"cached_tokens":512},"opencode":{"cost":0.00120450,"billing_source":"go-plus","allowance":120,"tokens":{"input":832,"output":120,"reasoning":42,"cache_read":512,"cache_write_5m":0,"cache_write_1h":0}}}}}

"#;

#[test]
fn anthropic_message_delta_yields_usage_observation() {
    let mut metering = metering();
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
    assert_eq!(obs.allowance().map(|a| a.as_decimal_lexeme()), Some("87"));
}

#[test]
fn responses_completed_yields_usage_observation() {
    let mut metering = metering();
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
fn opencode_tokens_fill_gaps_when_native_fields_absent() {
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","choices":[],"usage":{"opencode":{"cost":0.00000100,"billing_source":"go","tokens":{"input":11,"output":22,"reasoning":5,"cache_read":3,"cache_write_5m":4,"cache_write_1h":6}}}}

"#;
    let mut metering = metering();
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
fn cost_lexeme_is_never_reformatted() {
    for lexeme in ["0.10", "1e-5", "0.000000001"] {
        let chunk = format!(
            "data: {{\"id\":\"x\",\"object\":\"chat.completion.chunk\",\"choices\":[],\"usage\":{{\"prompt_tokens\":1,\"completion_tokens\":1,\"opencode\":{{\"cost\":{lexeme}}}}}}}\n\n"
        );
        let mut metering = metering();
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

#[test]
fn subscription_zero_cost_falls_back_to_nonzero_list_cost() {
    let body = br#"{"id":"chatcmpl-1","object":"chat.completion","model":"beam-contributor","usage":{"prompt_tokens":51,"completion_tokens":31,"cost":0,"opencode":{"billing_source":"go","list_cost":0.0042,"allowance":0,"tokens":{"input":51,"output":31}}}}"#;
    let mut metering = metering();
    let actions = metering.transform(
        Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec())),
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    let obs = &emitted[0];
    assert_eq!(
        obs.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.0042"),
        "subscription zero cost is a routing artifact; list_cost is the consumption measure"
    );
}

#[test]
fn zero_cost_is_truthful_under_free_billing() {
    let body = br#"{"id":"chatcmpl-1b","object":"chat.completion","model":"free-model","usage":{"prompt_tokens":51,"completion_tokens":31,"cost":0,"opencode":{"billing_source":"free","list_cost":0.0042,"allowance":0,"tokens":{"input":51,"output":31}}}}"#;
    let mut metering = metering();
    let actions = metering.transform(
        Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec())),
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    assert_eq!(
        emitted[0].cost().map(|c| c.as_decimal_lexeme()),
        Some("0"),
        "free billing never falls back to list_cost"
    );
}

#[test]
fn message_delta_real_world_go_billing_collects_cost_and_allowance() {
    // Real upstream shape (2026-12): subscription-billed Messages streams report
    // top-level cost as zero with list_cost/allowance carrying fractional dollars.
    let event = r#"data: {"type":"message_delta","delta":{"stop_reason":"tool_use","stop_sequence":null},"usage":{"cache_creation_input_tokens":0,"cache_read_input_tokens":50304,"cost":0,"input_tokens":3245,"opencode":{"allowance":0.00060652,"billing_source":"go","list_cost":0.00101086,"tokens":{"cache_read":50304,"cache_write_1h":0,"cache_write_5m":0,"input":3245,"output":622,"reasoning":306}},"output_tokens":622}}"#;
    let mut metering = metering();
    let frame = sse_frame(event);
    let actions = metering.transform(
        frame,
        &downstream_context(ProtocolFamily::AnthropicMessages),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    let obs = &emitted[0];
    assert_eq!(
        obs.cost().map(|c| c.as_decimal_lexeme()),
        Some("0.00101086"),
        "go-billing zero cost falls back to list_cost"
    );
    assert_eq!(
        obs.allowance().map(|a| a.as_decimal_lexeme()),
        Some("0.00060652"),
        "fractional-dollar allowance survives the wire"
    );
    assert_eq!(obs.cache_read_tokens(), Some(50304));
    assert_eq!(obs.billing_source(), Some("go"));
}

#[test]
fn list_cost_is_observed_when_opencode_cost_and_top_level_cost_are_absent() {
    let body = br#"{"id":"chatcmpl-2","object":"chat.completion","model":"glm-5","usage":{"prompt_tokens":51,"completion_tokens":31,"opencode":{"billing_source":"go","list_cost":0.0042,"allowance":1,"tokens":{"input":51,"output":31}}}}"#;
    let mut metering = metering();
    let actions = metering.transform(
        Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec())),
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    let obs = &emitted[0];
    assert_eq!(obs.cost().map(|c| c.as_decimal_lexeme()), Some("0.0042"));
}

#[test]
fn native_fields_win_over_opencode_fills() {
    // The merge invariant of `docs/specs/core/04-metering.md`: protocol-native
    // usage fields are authoritative; the normalized block only fills gaps.
    let chunk = r#"data: {"id":"x","object":"chat.completion.chunk","choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50,"opencode":{"tokens":{"input":11,"output":22}}}}

"#;
    let mut metering = metering();
    let actions = metering.transform(
        sse_frame(chunk),
        &downstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let (_, emitted) = split_actions(actions);
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].input_tokens(), Some(100), "native wins");
    assert_eq!(emitted[0].output_tokens(), Some(50), "native wins");
}

#[test]
fn headers_frames_forward_without_observation() {
    let mut metering = metering();
    let frame = Frame::Headers(HeaderBlock::from_bytes(b"HTTP/1.1 200 OK\r\n\r\n".to_vec()));
    let actions = metering.transform(frame, &downstream_context(ProtocolFamily::OpenAiResponses));
    let (_, emitted) = split_actions(actions);
    assert!(emitted.is_empty());
}
