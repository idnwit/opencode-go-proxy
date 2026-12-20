//! Tests for targeted `stream_options.include_usage` injection.

use crate::usage_edit::inject_include_usage;

#[test]
fn injects_stream_options_when_absent() {
    let body =
        br#"{"model":"muse-large","stream":true,"messages":[{"role":"user","content":"hi"}]}"#;
    let edited = inject_include_usage(body).expect("injection applies");
    let text = String::from_utf8(edited).expect("utf8");
    assert!(
        text.contains(r#""stream_options":{"include_usage":true},"#),
        "text={text}"
    );
    // Everything after the splice point is preserved byte-identical.
    assert!(
        text.ends_with(
            r#""model":"muse-large","stream":true,"messages":[{"role":"user","content":"hi"}]}"#
        ),
        "text={text}"
    );
}

#[test]
fn no_injection_when_include_usage_already_present() {
    let body =
        br#"{"model":"m","stream":true,"stream_options":{"include_usage":true},"messages":[]}"#;
    assert!(inject_include_usage(body).is_none());
}

#[test]
fn no_injection_when_include_usage_explicitly_false() {
    // An explicit client choice is not an omission; leave it alone.
    let body =
        br#"{"model":"m","stream":true,"stream_options":{"include_usage":false},"messages":[]}"#;
    assert!(inject_include_usage(body).is_none());
}

#[test]
fn injects_into_existing_stream_options_object() {
    let body = br#"{"model":"m","stream":true,"stream_options":{"other":1},"messages":[]}"#;
    let edited = inject_include_usage(body).expect("injection applies");
    let text = String::from_utf8(edited).expect("utf8");
    assert!(
        text.contains(r#""stream_options":{"include_usage":true,"other":1}"#),
        "text={text}"
    );
}

#[test]
fn prompt_text_mentioning_stream_options_does_not_confuse_scanner() {
    let body = br#"{"model":"m","stream":true,"messages":[{"role":"user","content":"use \"stream_options\":{\"include_usage\":true} please"}]}"#;
    let edited = inject_include_usage(body).expect("injection applies");
    let text = String::from_utf8(edited).expect("utf8");
    // Inserted at the top level, not inside the prompt string.
    assert!(
        text.starts_with(r#"{"stream_options":{"include_usage":true},"model""#),
        "text={text}"
    );
    let parsed: serde_json::Value = serde_json::from_str(&text).expect("valid json");
    assert_eq!(
        parsed["messages"][0]["content"],
        r#"use "stream_options":{"include_usage":true} please"#
    );
}

#[test]
fn partial_json_body_yields_no_edit() {
    let body = br#"{"model":"muse-large","stream":true,"messages":[{"role":"user""#;
    assert!(inject_include_usage(body).is_none());
}

#[test]
fn non_object_json_yields_no_edit() {
    for case in [br#"[1,2,3]"#.as_slice(), br#""string""#, br#"42"#] {
        assert!(inject_include_usage(case).is_none(), "case={case:?}");
    }
}

#[test]
fn stream_options_non_object_yields_no_edit() {
    let body = br#"{"model":"m","stream":true,"stream_options":"bogus","messages":[]}"#;
    assert!(inject_include_usage(body).is_none());
}

#[test]
fn injection_handles_leading_whitespace() {
    let body = b"  \n{\"stream\":true}";
    let edited = inject_include_usage(body).expect("injection applies");
    let text = String::from_utf8(edited).expect("utf8");
    assert_eq!(
        text,
        "  \n{\"stream_options\":{\"include_usage\":true},\"stream\":true}"
    );
    serde_json::from_str::<serde_json::Value>(&text).expect("valid json");
}

#[test]
fn edited_body_round_trips_with_exact_fields() {
    let body = br#"{"model":"deepseek-v4","stream":true,"max_tokens":1024,"messages":[]}"#;
    let edited = inject_include_usage(body).expect("injection applies");
    let parsed: serde_json::Value = serde_json::from_slice(&edited).expect("valid json");
    assert_eq!(
        parsed["stream_options"]["include_usage"],
        serde_json::json!(true)
    );
    assert_eq!(parsed["model"], "deepseek-v4");
    assert_eq!(parsed["max_tokens"], 1024);
}

#[test]
fn non_stream_body_is_never_edited() {
    // Live-traced fact: both real providers reject stream_options with a
    // 400 when stream is false; injection exists for stream metering only.
    let body =
        br#"{"model":"muse-large","stream":false,"messages":[{"role":"user","content":"hi"}]}"#;
    assert!(
        inject_include_usage(body).is_none(),
        "case=stream false never edited"
    );
}

#[test]
fn absent_stream_flag_means_non_streaming() {
    // OpenAI semantics: a missing stream flag defaults to false, so the
    // injection must not apply either.
    let body = br#"{"model":"muse-large","messages":[]}"#;
    assert!(
        inject_include_usage(body).is_none(),
        "case=absent stream flag never edited"
    );
}
