//! Offline unit tests for config validation, timestamp parsing, and error
//! classification helpers.

use crate::error::{classify_error_status, parse_entitlement_envelope};
use crate::time::parse_iso8601_z;
use crate::{OpenCodeGoConfig, OpenCodeGoConfigError};
use ocp_upstream_contract::UpstreamError;

#[test]
fn config_accepts_https_base_url() {
    let config = OpenCodeGoConfig::new(
        "https://opencode.ai/inference/go".to_string(),
        "ocp-test/1.0".to_string(),
    );
    assert!(config.is_ok(), "case=https_base");
}

#[test]
fn config_rejects_non_loopback_http() {
    let config =
        OpenCodeGoConfig::new("http://example.com".to_string(), "ocp-test/1.0".to_string());
    assert_eq!(
        config.err(),
        Some(OpenCodeGoConfigError::InvalidBaseUrl),
        "case=http_non_loopback"
    );
}

#[test]
fn config_accepts_loopback_http_for_fake_upstreams() {
    for url in [
        "http://127.0.0.1:8080",
        "http://127.0.0.2:9",
        "http://[::1]:9",
    ] {
        let config = OpenCodeGoConfig::new(url.to_string(), "ocp-test/1.0".to_string());
        assert!(config.is_ok(), "case=loopback url={url}");
    }
}

#[test]
fn config_rejects_cleartext_hostnames_even_localhost() {
    // Name resolution is environment-dependent, so cleartext HTTP is only
    // ever valid for exact loopback IP literals; `localhost` does not qualify.
    for url in [
        "http://localhost:9",
        "http://localhost.localdomain",
        "http://[0:0:0:0:0:0:0:1].example.com",
        "http://opencode.ai",
    ] {
        let config = OpenCodeGoConfig::new(url.to_string(), "ocp-test/1.0".to_string());
        assert_eq!(
            config.err(),
            Some(OpenCodeGoConfigError::InvalidBaseUrl),
            "case=cleartext_hostname url={url}"
        );
    }
}

#[test]
fn config_rejects_userinfo_query_and_fragment() {
    // Credentials in URLs, query strings, and fragments never belong in a
    // service base URL; accepting them silently would leak or confuse.
    for url in [
        "https://user@opencode.ai",
        "https://user:pass@opencode.ai",
        "https://opencode.ai/inference/go?token=x",
        "https://opencode.ai/inference/go#frag",
        "http://user@127.0.0.1:8080",
    ] {
        let config = OpenCodeGoConfig::new(url.to_string(), "ocp-test/1.0".to_string());
        assert_eq!(
            config.err(),
            Some(OpenCodeGoConfigError::InvalidBaseUrl),
            "case=url_components url={url}"
        );
    }
}

#[test]
fn config_rejects_empty_user_agent() {
    let config = OpenCodeGoConfig::new("https://opencode.ai".to_string(), String::new());
    assert_eq!(
        config.err(),
        Some(OpenCodeGoConfigError::InvalidUserAgent),
        "case=empty_user_agent"
    );
}

#[test]
fn config_strips_trailing_slash() {
    let config = OpenCodeGoConfig::new("https://opencode.ai/go/".to_string(), "ocp/1".to_string())
        .expect("valid config");
    assert_eq!(
        config.base_url(),
        "https://opencode.ai/go",
        "case=trailing_slash"
    );
}

#[test]
fn parses_spec_timestamp_examples() {
    // values computed from the unix epoch for the spec fixture dates
    let cases = [
        ("2026-11-21T15:00:00.000Z", 1_795_273_200),
        ("2026-11-23T00:00:00.000Z", 1_795_392_000),
        ("2026-12-01T00:00:00.000Z", 1_796_083_200),
        ("2026-11-21T15:00:00Z", 1_795_273_200),
    ];
    for (input, want) in cases {
        assert_eq!(parse_iso8601_z(input), Some(want), "case={input}");
    }
}

#[test]
fn rejects_malformed_timestamps() {
    for input in [
        "",
        "2026-13-21T15:00:00Z",      // month out of range
        "2026-11-31T15:00:00Z",      // November has 30 days
        "2026-11-21T25:00:00Z",      // hour out of range
        "2026-11-21T15:00:00",       // missing Z
        "2026-11-21 15:00:00Z",      // space instead of T
        "2026-11-21T15:00:00+01:00", // offsets unsupported by spec shape
        "not-a-date",
    ] {
        assert_eq!(parse_iso8601_z(input), None, "case={input}");
    }
}

#[test]
fn parses_leap_year_dates() {
    assert!(
        parse_iso8601_z("2028-02-29T00:00:00Z").is_some(),
        "case=leap_valid"
    );
    assert_eq!(
        parse_iso8601_z("2027-02-29T00:00:00Z"),
        None,
        "case=leap_invalid"
    );
}

#[test]
fn classifies_failover_statuses() {
    let cases = [
        (401, UpstreamError::InvalidCredential),
        (403, UpstreamError::InvalidCredential),
        (429, UpstreamError::RateLimited),
        (500, UpstreamError::ServerError),
        (502, UpstreamError::ServerError),
        (503, UpstreamError::ServerError),
    ];
    for (status, want) in cases {
        assert_eq!(
            classify_error_status(status, b"{}"),
            Some(want),
            "case=status_{status}"
        );
    }
}

#[test]
fn pass_through_statuses_are_not_errors() {
    for status in [200, 201, 400, 404, 422] {
        assert_eq!(
            classify_error_status(status, b""),
            None,
            "case=status_{status}"
        );
    }
}

#[test]
fn parses_entitlement_envelope_shape() {
    let body =
        br#"{"type":"error","error":{"type":"EntitlementError","message":"no Go subscription"}}"#;
    assert!(
        parse_entitlement_envelope(body).is_some(),
        "case=spec_shape"
    );
}

#[test]
fn rejects_non_entitlement_envelopes() {
    for body in [
        br#"{"type":"error","error":{"type":"OtherError","message":"x"}}"#.as_slice(),
        br#"{"error":"string shape"}"#.as_slice(),
        b"<html>cloudflare</html>".as_slice(),
        b"".as_slice(),
    ] {
        assert!(parse_entitlement_envelope(body).is_none(), "case={body:?}");
    }
}

#[test]
fn rejects_adversarial_years_without_panicking() {
    // Year 0000 underflowed the civil-date conversion before; every
    // pre-epoch or zero-shaped year must reject, never panic.
    for input in [
        "0000-01-01T00:00:00Z",
        "0000-02-29T00:00:00Z",
        "0000-12-31T23:59:59Z",
        "0001-01-01T00:00:00Z",
        "1969-12-31T23:59:59Z",
    ] {
        assert_eq!(parse_iso8601_z(input), None, "case={input}");
    }
    assert_eq!(
        parse_iso8601_z("1970-01-01T00:00:00Z"),
        Some(0),
        "case=epoch_start"
    );
}

#[test]
fn rejects_non_ascii_without_slice_panics() {
    // Multibyte characters straddle the fixed parse positions; rejection
    // must never panic on untrusted meter payloads.
    for input in [
        "202é-11-21T15:00:00Z",
        "２０２６-11-21T15:00:00Z",
        "2026-11-21T15:00:00Z\u{85}",
    ] {
        assert_eq!(parse_iso8601_z(input), None, "case={input}");
    }
}
