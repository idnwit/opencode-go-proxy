use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, UsageObservation};

use crate::{
    Attribution, MeteringError, MicroUsd, RequestTiming, UsageRecordId, UsageStatus,
    normalize_cost, record_from_observation,
};

fn cost(lexeme: &str) -> ObservedCost {
    ObservedCost::from_decimal_lexeme(lexeme.to_owned())
}

fn attribution() -> Attribution {
    Attribution::new(
        UserId::new("user-1"),
        DownstreamKeyId::new("ds-key-1"),
        KeyId::new("up-key-1"),
        SessionId::new("session-1"),
    )
}

fn observation(
    protocol: ProtocolFamily,
    cost_lexeme: Option<&str>,
    tokens: ObservedTokens,
) -> UsageObservation {
    UsageObservation::new(
        protocol,
        Some("claude-test".to_owned()),
        tokens,
        cost_lexeme.map(|c| ObservedCost::from_decimal_lexeme(c.to_owned())),
        Some("go".to_owned()),
        Some(ObservedCost::from_decimal_lexeme("0.000002".to_owned())),
    )
}

fn full_tokens() -> ObservedTokens {
    ObservedTokens::new(Some(10), Some(20), Some(5), Some(3), Some(2))
}

fn timing() -> RequestTiming {
    RequestTiming::new(1_700_000_000_000, Some(120), 950)
}

#[test]
fn cost_exact_whole_dollars() {
    let got = normalize_cost(&cost("1")).expect("whole dollar cost is exact");
    assert_eq!(got, MicroUsd::new(1_000_000));
}

#[test]
fn cost_exact_fractional() {
    let cases = [
        ("0.000001", 1_u64),
        ("0.1", 100_000),
        ("1.23", 1_230_000),
        ("12.345678", 12_345_678),
    ];
    for (lexeme, want) in cases {
        let got = normalize_cost(&cost(lexeme)).expect("exact cost normalizes");
        assert_eq!(got.value(), want, "case={lexeme}");
    }
}

#[test]
fn cost_zero() {
    for lexeme in ["0", "0.0", "0.000000", "00.000"] {
        let got = normalize_cost(&cost(lexeme)).expect("zero cost normalizes");
        assert_eq!(got.value(), 0, "case={lexeme}");
    }
}

#[test]
fn cost_rounds_half_up_beyond_micro_precision() {
    let cases = [
        ("0.0000004", 0_u64),
        ("0.0000005", 1),
        ("0.0000005000001", 1),
        ("1.0000005", 1_000_001),
    ];
    for (lexeme, want) in cases {
        let got = normalize_cost(&cost(lexeme)).expect("sub-micro cost rounds half-up");
        assert_eq!(got.value(), want, "case={lexeme}");
    }
}

#[test]
fn cost_trailing_zeros_beyond_precision_stay_exact() {
    let got = normalize_cost(&cost("0.100000000")).expect("trailing zeros are exact");
    assert_eq!(got.value(), 100_000);
}

#[test]
fn cost_rejects_negative() {
    for lexeme in ["-1", "-0.000001"] {
        assert_eq!(
            normalize_cost(&cost(lexeme)),
            Err(MeteringError::InvalidCost),
            "case={lexeme}"
        );
    }
}

#[test]
fn cost_rejects_malformed() {
    for lexeme in ["", ".", "abc", "1.2.3", "1e-3", "+1", " 1", "1 "] {
        assert_eq!(
            normalize_cost(&cost(lexeme)),
            Err(MeteringError::InvalidCost),
            "case={lexeme}"
        );
    }
}

#[test]
fn cost_accepts_u64_max_exactly() {
    let got = normalize_cost(&cost("18446744073709.551615")).expect("u64::MAX micros fits");
    assert_eq!(got.value(), u64::MAX);
}

#[test]
fn cost_rejects_overflow() {
    for lexeme in [
        "18446744073710",
        "18446744073709551615",
        "99999999999999999999",
    ] {
        assert_eq!(
            normalize_cost(&cost(lexeme)),
            Err(MeteringError::InvalidCost),
            "case={lexeme}"
        );
    }
}

#[test]
fn cost_rejects_rounding_overflow() {
    assert_eq!(
        normalize_cost(&cost("18446744073709.5516155")),
        Err(MeteringError::InvalidCost)
    );
}

#[test]
fn record_carries_all_observed_fields_per_protocol() {
    let protocols = [
        ProtocolFamily::AnthropicMessages,
        ProtocolFamily::OpenAiResponses,
        ProtocolFamily::OpenAiChatCompletions,
    ];
    for protocol in protocols {
        let obs = observation(protocol, Some("0.001234"), full_tokens());
        let record = record_from_observation(
            UsageRecordId::new("rec-1"),
            &obs,
            attribution(),
            timing(),
            UsageStatus::Completed,
        )
        .expect("complete observation records");
        assert_eq!(record.protocol(), protocol, "case={protocol:?}");
        assert_eq!(record.model(), Some("claude-test"), "case={protocol:?}");
        assert_eq!(record.input_tokens(), Some(10), "case={protocol:?}");
        assert_eq!(record.output_tokens(), Some(20), "case={protocol:?}");
        assert_eq!(record.reasoning_tokens(), Some(5), "case={protocol:?}");
        assert_eq!(record.cache_read_tokens(), Some(3), "case={protocol:?}");
        assert_eq!(record.cache_write_tokens(), Some(2), "case={protocol:?}");
        assert_eq!(
            record.cost(),
            Some(MicroUsd::new(1_234)),
            "case={protocol:?}"
        );
        assert_eq!(record.billing_source(), Some("go"), "case={protocol:?}");
        assert_eq!(record.allowance(), Some(2), "case={protocol:?}");
        assert_eq!(record.status(), UsageStatus::Completed, "case={protocol:?}");
    }
}

#[test]
fn record_carries_timing_and_attribution() {
    let obs = observation(ProtocolFamily::AnthropicMessages, Some("1"), full_tokens());
    let record = record_from_observation(
        UsageRecordId::new("rec-1"),
        &obs,
        attribution(),
        timing(),
        UsageStatus::Completed,
    )
    .expect("complete observation records");
    assert_eq!(record.id().as_str(), "rec-1");
    assert_eq!(record.timestamp_unix_ms(), 1_700_000_000_000);
    assert_eq!(record.first_byte_ms(), Some(120));
    assert_eq!(record.total_ms(), 950);
    assert_eq!(record.attribution().user_id().as_str(), "user-1");
    assert_eq!(
        record.attribution().downstream_key_id().as_str(),
        "ds-key-1"
    );
    assert_eq!(record.attribution().upstream_key_id().as_str(), "up-key-1");
    assert_eq!(record.attribution().session_id().as_str(), "session-1");
}

#[test]
fn record_without_cost_keeps_cost_absent() {
    let obs = observation(ProtocolFamily::OpenAiResponses, None, full_tokens());
    let record = record_from_observation(
        UsageRecordId::new("rec-1"),
        &obs,
        attribution(),
        timing(),
        UsageStatus::Completed,
    )
    .expect("token-only observation records");
    assert_eq!(record.cost(), None);
    assert_eq!(record.input_tokens(), Some(10));
}

#[test]
fn record_incomplete_stream_keeps_absent_tokens() {
    let empty = ObservedTokens::new(None, None, None, None, None);
    let obs = observation(ProtocolFamily::OpenAiChatCompletions, None, empty);
    let record = record_from_observation(
        UsageRecordId::new("rec-1"),
        &obs,
        attribution(),
        timing(),
        UsageStatus::Incomplete,
    )
    .expect("incomplete stream still records");
    assert_eq!(record.status(), UsageStatus::Incomplete);
    assert_eq!(record.input_tokens(), None);
    assert_eq!(record.output_tokens(), None);
}

#[test]
fn record_rejects_missing_model() {
    let obs = UsageObservation::new(
        ProtocolFamily::AnthropicMessages,
        None,
        full_tokens(),
        None,
        None,
        None,
    );
    let result = record_from_observation(
        UsageRecordId::new("rec-1"),
        &obs,
        attribution(),
        timing(),
        UsageStatus::Failed,
    );
    assert_eq!(result.err(), Some(MeteringError::MissingField));
}

#[test]
fn malformed_cost_degrades_to_absent_and_tokens_survive() {
    let obs = observation(
        ProtocolFamily::AnthropicMessages,
        Some("-0.5"),
        full_tokens(),
    );
    let record = record_from_observation(
        UsageRecordId::new("rec-1"),
        &obs,
        attribution(),
        timing(),
        UsageStatus::Completed,
    )
    .expect("malformed cost must not discard the record");
    assert_eq!(record.cost(), None, "cost degrades to absent");
    assert_eq!(record.input_tokens(), Some(10), "tokens survive");
    assert_eq!(record.output_tokens(), Some(20));
    assert_eq!(record.reasoning_tokens(), Some(5));
    assert_eq!(record.model(), Some("claude-test"));
}

#[test]
fn metering_error_display_and_source() {
    use std::error::Error;
    for error in [MeteringError::InvalidCost, MeteringError::MissingField] {
        let display = format!("{error}");
        assert!(!display.is_empty());
        assert_ne!(display, error.code(), "display is human-facing prose");
        assert!(error.source().is_none());
    }
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(MeteringError::InvalidCost.code(), "invalid_usage_cost");
    assert_eq!(MeteringError::MissingField.code(), "missing_usage_field");
}
