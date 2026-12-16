//! Tests for the ingress rewrite transform.

use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, HeaderBlock, ProtocolFamily, SecretHeader, Transform,
    TransformContext,
};

use crate::{IngressRewrite, IngressRewriteConfig};

fn config() -> IngressRewriteConfig {
    IngressRewriteConfig::new(
        "/inference/go".to_owned(),
        "opencode-go-proxy/0.1.0".to_owned(),
        true,
    )
}

fn upstream_context(protocol: ProtocolFamily) -> TransformContext {
    TransformContext::new(
        Direction::DownstreamToUpstream,
        protocol,
        Some("sess-synthesized-123".to_owned()),
        Some(SecretHeader::new("Bearer oc_sk_fake_test_key".to_owned())),
    )
}

fn head_frame(head: &str) -> Frame {
    Frame::Headers(HeaderBlock::from_bytes(head.as_bytes().to_vec()))
}

fn rewritten_head(actions: Vec<Action>) -> String {
    assert_eq!(actions.len(), 1);
    let Action::Replace(Frame::Headers(headers)) = &actions[0] else {
        panic!("expected replace-headers action");
    };
    String::from_utf8(headers.as_bytes().to_vec()).expect("utf8")
}

#[test]
fn url_rewrite_prepends_upstream_prefix() {
    let mut rewrite = IngressRewrite::new(config());
    let head = "POST /anthropic/v1/messages HTTP/1.1\r\nHost: downstream.local\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::AnthropicMessages),
    ));
    assert!(
        out.starts_with("POST /inference/go/anthropic/v1/messages HTTP/1.1\r\n"),
        "out={out}"
    );
}

#[test]
fn authorization_is_replaced_with_upstream_key() {
    let mut rewrite = IngressRewrite::new(config());
    let head = "POST /openai/v1/responses HTTP/1.1\r\nAuthorization: Bearer downstream-secret\r\nHost: x\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::OpenAiResponses),
    ));
    assert!(
        out.contains("Authorization: Bearer oc_sk_fake_test_key\r\n"),
        "out={out}"
    );
    assert!(
        !out.contains("downstream-secret"),
        "downstream key leaked: {out}"
    );
}

#[test]
fn session_header_synthesized_when_absent() {
    let mut rewrite = IngressRewrite::new(config());
    let head = "POST /openai/v1/responses HTTP/1.1\r\nHost: x\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::OpenAiResponses),
    ));
    assert!(
        out.contains("x-opencode-session: sess-synthesized-123\r\n"),
        "out={out}"
    );
}

#[test]
fn session_header_forwarded_unchanged_when_present() {
    let mut rewrite = IngressRewrite::new(config());
    let head =
        "POST /openai/v1/responses HTTP/1.1\r\nx-opencode-session: client-own-session\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::OpenAiResponses),
    ));
    assert!(
        out.contains("x-opencode-session: client-own-session\r\n"),
        "out={out}"
    );
    assert!(!out.contains("sess-synthesized-123"), "out={out}");
}

#[test]
fn user_agent_replaced_with_proxy_plus_client() {
    let mut rewrite = IngressRewrite::new(config());
    let head =
        "POST /openai/v1/chat/completions HTTP/1.1\r\nUser-Agent: pi-coding-agent/2.0\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::OpenAiChatCompletions),
    ));
    assert!(
        out.contains("User-Agent: opencode-go-proxy/0.1.0 pi-coding-agent/2.0\r\n"),
        "out={out}"
    );
}

#[test]
fn authorization_injected_when_absent_and_secret_available() {
    let mut rewrite = IngressRewrite::new(config());
    let head = "POST /openai/v1/responses HTTP/1.1\r\nHost: x\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::OpenAiResponses),
    ));
    assert!(
        out.contains("Authorization: Bearer oc_sk_fake_test_key\r\n"),
        "out={out}"
    );
}

#[test]
fn inbound_authorization_stripped_when_no_upstream_secret() {
    let mut rewrite = IngressRewrite::new(config());
    let head = "POST /openai/v1/responses HTTP/1.1\r\nAuthorization: Bearer downstream-secret\r\nHost: x\r\n\r\n";
    let context = TransformContext::new(
        Direction::DownstreamToUpstream,
        ProtocolFamily::OpenAiResponses,
        Some("sess-1".to_owned()),
        None,
    );
    let out = rewritten_head(rewrite.transform(head_frame(head), &context));
    assert!(
        !out.to_ascii_lowercase().contains("authorization"),
        "downstream credential must be stripped, got: {out}"
    );
    assert!(
        !out.contains("downstream-secret"),
        "downstream key leaked: {out}"
    );
}

#[test]
fn unrelated_headers_preserved_verbatim_in_order() {
    let mut rewrite = IngressRewrite::new(config());
    let head = "POST /anthropic/v1/messages HTTP/1.1\r\nanthropic-beta: interleaved-thinking-2025-05-14\r\nX-Custom: yes\r\nanthropic-version: 2023-06-01\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::AnthropicMessages),
    ));
    let beta = out
        .find("anthropic-beta: interleaved-thinking-2025-05-14")
        .expect("beta");
    let custom = out.find("X-Custom: yes").expect("custom");
    let version = out.find("anthropic-version: 2023-06-01").expect("version");
    assert!(beta < custom && custom < version, "order changed: {out}");
}

#[test]
fn malformed_head_forwards_byte_identical() {
    let mut rewrite = IngressRewrite::new(config());
    let garbage = b"this is not a request head at all";
    let frame = Frame::Headers(HeaderBlock::from_bytes(garbage.to_vec()));
    let actions = rewrite.transform(frame, &upstream_context(ProtocolFamily::AnthropicMessages));
    assert_eq!(actions.len(), 1);
    let Action::Forward(frame) = &actions[0] else {
        panic!("expected forward, got replace/drop/emit");
    };
    assert_eq!(frame.as_bytes(), garbage);
}

#[test]
fn chat_completions_body_gains_include_usage() {
    let mut rewrite = IngressRewrite::new(config());
    let body = br#"{"model":"muse-large","stream":true,"messages":[]}"#;
    let frame = Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec()));
    let actions = rewrite.transform(
        frame,
        &upstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    assert_eq!(actions.len(), 1);
    let Action::Replace(frame) = &actions[0] else {
        panic!("expected replace");
    };
    let text = String::from_utf8(frame.as_bytes().to_vec()).expect("utf8");
    assert!(
        text.contains(r#""stream_options":{"include_usage":true}"#),
        "text={text}"
    );
}

#[test]
fn include_usage_not_injected_for_other_protocols() {
    let mut rewrite = IngressRewrite::new(config());
    for protocol in [
        ProtocolFamily::AnthropicMessages,
        ProtocolFamily::OpenAiResponses,
    ] {
        let body = br#"{"model":"muse-large","stream":true,"messages":[]}"#;
        let frame = Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec()));
        let actions = rewrite.transform(frame, &upstream_context(protocol));
        let Action::Forward(frame) = &actions[0] else {
            panic!("protocol={protocol:?} expected forward");
        };
        assert_eq!(frame.as_bytes(), body, "protocol={protocol:?}");
    }
}

#[test]
fn include_usage_not_injected_when_disabled() {
    let mut rewrite = IngressRewrite::new(IngressRewriteConfig::new(
        String::new(),
        "opencode-go-proxy/0.1.0".to_owned(),
        false,
    ));
    let body = br#"{"model":"m","messages":[]}"#;
    let frame = Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec()));
    let actions = rewrite.transform(
        frame,
        &upstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let Action::Forward(frame) = &actions[0] else {
        panic!("expected forward");
    };
    assert_eq!(frame.as_bytes(), body);
}

#[test]
fn partial_body_chunk_forwards_unchanged() {
    let mut rewrite = IngressRewrite::new(config());
    let body = br#"{"model":"muse-large","messages":[{"role":"user""#;
    let frame = Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec()));
    let actions = rewrite.transform(
        frame,
        &upstream_context(ProtocolFamily::OpenAiChatCompletions),
    );
    let Action::Forward(frame) = &actions[0] else {
        panic!("expected forward");
    };
    assert_eq!(frame.as_bytes(), body);
}

#[test]
fn downstream_direction_frames_pass_untouched() {
    let mut rewrite = IngressRewrite::new(config());
    let context = TransformContext::new(
        Direction::UpstreamToDownstream,
        ProtocolFamily::OpenAiChatCompletions,
        None,
        None,
    );
    let body = br#"{"model":"m","messages":[]}"#;
    let frame = Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec()));
    let actions = rewrite.transform(frame, &context);
    let Action::Forward(frame) = &actions[0] else {
        panic!("expected forward");
    };
    assert_eq!(frame.as_bytes(), body);
}

#[test]
fn empty_prefix_leaves_path_unchanged() {
    let mut rewrite = IngressRewrite::new(IngressRewriteConfig::new(
        String::new(),
        "opencode-go-proxy/0.1.0".to_owned(),
        true,
    ));
    let head = "POST /openai/v1/responses HTTP/1.1\r\nHost: x\r\n\r\n";
    let out = rewritten_head(rewrite.transform(
        head_frame(head),
        &upstream_context(ProtocolFamily::OpenAiResponses),
    ));
    assert!(
        out.starts_with("POST /openai/v1/responses HTTP/1.1\r\n"),
        "out={out}"
    );
}
