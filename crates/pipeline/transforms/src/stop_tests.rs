//! Stop-sequence emulation tests.

use ocp_pipeline_core::{
    Action, BodyChunk, Direction, Frame, ProtocolFamily, SseEvent, Transform, TransformContext,
};
use serde_json::{Value, json};

use crate::StopSequenceEmulation;

fn sse(value: &Value) -> Vec<u8> {
    // The extra space marks original wire bytes: a rebuilt event lacks it.
    format!(
        "event: {}\ndata:  {value}\n\n",
        value["type"].as_str().unwrap_or("x")
    )
    .into_bytes()
}

fn run(emulation: &mut StopSequenceEmulation, frame: Frame) -> Vec<u8> {
    let context = TransformContext::new(
        Direction::UpstreamToDownstream,
        ProtocolFamily::AnthropicMessages,
        None,
    );
    let mut out = Vec::new();
    for action in emulation.transform(frame, &context) {
        if let Action::Forward(frame) | Action::Replace(frame) = action {
            out.extend_from_slice(frame.as_bytes());
        }
    }
    out
}

fn run_stream(stops: &[&str], events: &[Value]) -> Vec<u8> {
    let mut emulation =
        StopSequenceEmulation::new(stops.iter().map(|stop| (*stop).to_owned()).collect());
    events
        .iter()
        .flat_map(|value| {
            let event = SseEvent::from_raw(None, value.to_string().into_bytes(), sse(value));
            run(&mut emulation, Frame::ServerSentEvent(event))
        })
        .collect()
}

fn run_document(stops: &[&str], body: &[u8]) -> Vec<u8> {
    let mut emulation =
        StopSequenceEmulation::new(stops.iter().map(|stop| (*stop).to_owned()).collect());
    run(
        &mut emulation,
        Frame::BodyChunk(BodyChunk::from_bytes(body.to_vec())),
    )
}

fn parse(bytes: &[u8]) -> Vec<Value> {
    String::from_utf8(bytes.to_vec())
        .expect("utf8")
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|data| serde_json::from_str(data.trim()).expect("event json"))
        .collect()
}

fn kinds(events: &[Value]) -> Vec<&str> {
    events
        .iter()
        .map(|event| event["type"].as_str().expect("type"))
        .collect()
}

fn text_of(events: &[Value]) -> String {
    events
        .iter()
        .filter_map(|event| event["delta"]["text"].as_str())
        .collect()
}

fn start(index: u64, kind: &str) -> Value {
    let block = match kind {
        "text" => json!({"type": "text", "text": ""}),
        "thinking" => json!({"type": "thinking", "thinking": ""}),
        _ => json!({"type": "tool_use", "id": "t", "name": "n", "input": {}}),
    };
    json!({"type": "content_block_start", "index": index, "content_block": block})
}

fn text(index: u64, text: &str) -> Value {
    json!({"type": "content_block_delta", "index": index, "delta": {"type": "text_delta", "text": text}})
}

fn stop(index: u64) -> Value {
    json!({"type": "content_block_stop", "index": index})
}

fn tail() -> [Value; 2] {
    [
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}, "usage": {"output_tokens": 9}}),
        json!({"type": "message_stop"}),
    ]
}

fn text_stream(deltas: &[&str]) -> Vec<Value> {
    let mut events = vec![
        json!({"type": "message_start", "message": {}}),
        start(0, "text"),
    ];
    events.extend(deltas.iter().map(|delta| text(0, delta)));
    events.push(stop(0));
    events.extend(tail());
    events
}

#[test]
fn every_split_yields_the_same_truncated_text() {
    let full = "é<block>yes</blo</block>tail</block>";
    let bounds: Vec<usize> = full.char_indices().map(|(index, _)| index).collect();
    for &first in &bounds {
        for &second in bounds.iter().filter(|second| **second >= first) {
            let deltas = [&full[..first], &full[first..second], &full[second..]];
            let events = parse(&run_stream(&["</block>"], &text_stream(&deltas)));
            assert_eq!(text_of(&events), "é<block>yes</blo", "case={deltas:?}");
            let kinds = kinds(&events);
            assert_eq!(
                kinds[kinds.len() - 3..],
                ["content_block_stop", "message_delta", "message_stop"],
                "case={deltas:?}"
            );
            let closes = kinds.iter().filter(|kind| **kind == "content_block_stop");
            assert_eq!(closes.count(), 1, "case=block closes once {deltas:?}");
            let delta = &events[events.len() - 2];
            assert_eq!(delta["delta"]["stop_reason"], "stop_sequence");
            assert_eq!(delta["delta"]["stop_sequence"], "</block>");
            assert_eq!(delta["usage"]["output_tokens"], 9, "case=usage kept");
        }
    }
}

#[test]
fn overlapping_sequences_pick_the_first_completed_match() {
    for deltas in [vec!["xabcd"], vec!["xa", "b", "c", "d"], vec!["xab", "cd"]] {
        let events = parse(&run_stream(&["abcd", "bc"], &text_stream(&deltas)));
        assert_eq!(text_of(&events), "xa", "case={deltas:?}");
        assert_eq!(events[events.len() - 2]["delta"]["stop_sequence"], "bc");
    }
    let events = parse(&run_stream(&["bc", "abc"], &text_stream(&["xabc"])));
    assert_eq!(text_of(&events), "x", "case=tie goes to the longest");
}

#[test]
fn unmatched_streams_keep_their_bytes_and_text() {
    let events = text_stream(&["hello", " world"]);
    let original: Vec<u8> = events.iter().flat_map(sse).collect();
    assert_eq!(run_stream(&["</block>"], &events), original);

    // A held tail that never completes is released before the block closes.
    let out = parse(&run_stream(
        &["</block>"],
        &text_stream(&["a</bl", "ue", "</b"]),
    ));
    assert_eq!(text_of(&out), "a</blue</b");
    assert_eq!(out[out.len() - 2]["delta"]["stop_reason"], "end_turn");
}

#[test]
fn thinking_and_tool_input_never_match_and_later_blocks_drop() {
    let thinking = json!({"type": "content_block_delta", "index": 0, "delta": {"type": "thinking_delta", "thinking": "END"}});
    let input = json!({"type": "content_block_delta", "index": 1, "delta": {"type": "input_json_delta", "partial_json": "END"}});
    let mut events = vec![
        start(0, "thinking"),
        thinking,
        stop(0),
        start(1, "tool_use"),
        input,
        stop(1),
        start(2, "text"),
        text(2, "okEND"),
        stop(2),
        start(3, "tool_use"),
        stop(3),
    ];
    let untouched: Vec<u8> = events[..7].iter().flat_map(sse).collect();
    events.extend(tail());
    let out = run_stream(&["END"], &events);
    assert!(out.starts_with(&untouched), "case=earlier blocks unchanged");
    assert_eq!(
        kinds(&parse(&out))[7..],
        [
            "content_block_delta",
            "content_block_stop",
            "message_delta",
            "message_stop"
        ]
    );
}

#[test]
fn initial_block_text_and_errors_are_handled() {
    let mut first = start(0, "text");
    first["content_block"]["text"] = json!("aEN");
    let error = json!({"type": "error", "error": {"type": "overloaded_error"}});
    let events = [first, text(0, "Db"), error.clone()];
    let out = parse(&run_stream(&["END"], &events));
    assert_eq!(text_of(&out), "a");
    assert_eq!(out.last(), Some(&error), "case=errors pass after a match");
}

#[test]
fn documents_truncate_at_the_match_or_stay_identical() {
    let body = br#"{"id":"m", "content":[{"type":"thinking","thinking":"END"},{"type":"text","text":"yesEND more"},{"type":"tool_use","id":"t"}],"stop_reason":"end_turn","usage":{"output_tokens":7,"cost":0.10}}"#;
    let out: Value = serde_json::from_slice(&run_document(&["END"], body)).expect("json");
    assert_eq!(out["content"].as_array().expect("content").len(), 2);
    assert_eq!(out["content"][1]["text"], "yes");
    assert_eq!(out["stop_reason"], "stop_sequence");
    assert_eq!(out["stop_sequence"], "END");
    assert_eq!(out["usage"]["cost"].to_string(), "0.10", "case=lexeme kept");

    for body in [
        &br#"{ "content":[{"type":"text","text":"yes"}] }"#[..],
        b"not json",
        br#"{"error":"END"}"#,
    ] {
        assert_eq!(run_document(&["END", ""], body), body);
    }
}
