//! Boundary validation tests for request construction.

use super::*;

fn request_with_headers(headers: Vec<DownstreamHeader>) -> Result<InferenceRequest, ProxyError> {
    InferenceRequest::new(
        ProtocolFamily::AnthropicMessages,
        "/anthropic/v1/messages".to_owned(),
        headers,
        b"{}".to_vec(),
        DownstreamCredential::new("token".to_owned()),
        None,
    )
}

#[test]
fn crlf_in_header_value_rejected_at_construction() {
    for (case, value) in [
        ("cr", "good\rinjected: evil"),
        ("lf", "good\ninjected: evil"),
        ("crlf", "good\r\ninjected: evil"),
        ("nul", "good\0evil"),
    ] {
        let result = request_with_headers(vec![DownstreamHeader::new(
            "x-test".to_owned(),
            value.to_owned(),
        )]);
        assert!(result.is_err(), "case={case}");
        assert_eq!(
            result.err().map(|e| e.code()),
            Some(ErrorCode::ValidationError),
            "case={case}"
        );
    }
}

#[test]
fn control_in_header_name_rejected_at_construction() {
    for (case, name) in [
        ("cr", "x-bad\rname"),
        ("lf", "x-bad\nname"),
        ("space", "x bad"),
        ("colon", "x:bad"),
        ("empty", ""),
    ] {
        let result = request_with_headers(vec![DownstreamHeader::new(
            name.to_owned(),
            "fine".to_owned(),
        )]);
        assert!(result.is_err(), "case={case}");
    }
}

#[test]
fn ordinary_headers_pass_validation() {
    let result = request_with_headers(vec![
        DownstreamHeader::new("x-opencode-session".to_owned(), "abc".to_owned()),
        DownstreamHeader::new("anthropic-version".to_owned(), "2023-06-01".to_owned()),
    ]);
    assert!(result.is_ok(), "ordinary headers accepted");
}

#[test]
fn control_in_path_rejected_at_construction() {
    let result = InferenceRequest::new(
        ProtocolFamily::AnthropicMessages,
        "/anthropic/v1/messages\r\ninjected".to_owned(),
        vec![],
        b"{}".to_vec(),
        DownstreamCredential::new("token".to_owned()),
        None,
    );
    assert!(result.is_err(), "path control bytes rejected");
}
