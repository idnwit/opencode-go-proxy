//! Stop-stage request edit and framing tests.

use ocp_edge_api::DownstreamHeader;

use super::*;

fn take(body: &str) -> (Option<Vec<String>>, String) {
    let mut bytes = body.as_bytes().to_vec();
    let stops = take_stop_sequences(ProtocolFamily::AnthropicMessages, &mut bytes);
    (stops, String::from_utf8(bytes).expect("utf8"))
}

#[test]
fn removal_keeps_every_other_byte() {
    for (body, expected) in [
        (r#"{"stop_sequences":["a"],"n": 1e0}"#, r#"{"n": 1e0}"#),
        (r#"{ "n":1, "stop_sequences" : ["a","]"] }"#, r#"{ "n":1}"#),
        (
            r#"{"a":[1,{"stop_sequences":["x"]}], "stop_sequences":["a"], "z":"\",{"}"#,
            r#"{"a":[1,{"stop_sequences":["x"]}], "z":"\",{"}"#,
        ),
        (r#"{"stop_sequences":["a"]}"#, "{}"),
        (
            r#"{"stop\u005fsequences":0,"n":1,"stop_sequences":["a"]}"#,
            r#"{"n":1}"#,
        ),
    ] {
        let (stops, out) = take(body);
        assert!(stops.is_some(), "case={body}");
        assert_eq!(out, expected, "case={body}");
    }
}

#[test]
fn nothing_to_emulate_leaves_the_body_untouched() {
    for body in [
        r#"{"n":1}"#,
        r#"{"stop_sequences":null}"#,
        r#"{"stop_sequences":[]}"#,
        r#"{"stop_sequences":[""]}"#,
        r#"{"stop_sequences":["a",1]}"#,
        r#"{"stop_sequences":"a"}"#,
        "not json",
    ] {
        assert_eq!(take(body), (None, body.to_owned()), "case={body}");
    }
    let mut body = br#"{"stop_sequences":["a"]}"#.to_vec();
    assert!(take_stop_sequences(ProtocolFamily::OpenAiChatCompletions, &mut body).is_none());
    assert_eq!(body, br#"{"stop_sequences":["a"]}"#);
}

fn head(status: u16, content_type: &str) -> InferenceResponseHead {
    InferenceResponseHead::new(
        status,
        vec![DownstreamHeader::new(
            "content-type".to_owned(),
            content_type.to_owned(),
        )],
    )
}

#[test]
fn only_successful_responses_get_a_stage() {
    assert!(StopStage::for_response(&head(400, "application/json"), vec!["a".into()]).is_none());
    assert!(StopStage::for_response(&head(200, "application/json"), vec!["a".into()]).is_some());
}

#[test]
fn split_documents_truncate_and_oversized_ones_fail() {
    let mut stage =
        StopStage::for_response(&head(200, "application/json"), vec!["END".into()]).expect("stage");
    let body = br#"{"content":[{"type":"text","text":"okEND!"}],"stop_reason":"end_turn"}"#;
    for part in body.chunks(7) {
        assert!(stage.accept(part).expect("accept").is_empty());
    }
    let out: Value = serde_json::from_slice(&stage.finish()).expect("json");
    assert_eq!(out["content"][0]["text"], "ok");
    assert_eq!(out["stop_sequence"], "END");
    assert!(stage.finish().is_empty(), "case=finish is terminal");

    let error = stage
        .accept(&vec![b' '; MAX_EMULATED_BODY_BYTES + 1])
        .expect_err("case=oversized fails closed");
    assert_eq!(error.code(), ErrorCode::UpstreamUnreachableError);
}
