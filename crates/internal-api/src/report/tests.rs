use super::*;

fn sample_record() -> UsageRecordWire {
    UsageRecordWire::new(
        "rec-1".to_owned(),
        1_700_000_000_000,
        "user-1".to_owned(),
        "dk-1".to_owned(),
        "uk-1".to_owned(),
        "sess-1".to_owned(),
        ProtocolWire::ChatCompletions,
        UsageStatusWire::Completed,
        1240,
    )
    .with_model(Some("gpt-5".to_owned()))
    .with_tokens(Some(10), Some(20), None, Some(3), None)
    .with_cost_micro_usd(Some(42))
    .with_billing_source(Some("subscription".to_owned()))
    .with_allowance(Some(1))
    .with_first_byte_ms(Some(120))
}

#[test]
fn usage_record_round_trip() {
    let record = sample_record();
    let json = serde_json::to_string(&record).unwrap();
    let back: UsageRecordWire = serde_json::from_str(&json).unwrap();
    assert_eq!(back, record, "case=round-trip");
}

#[test]
fn protocol_uses_spec_wire_keys() {
    let cases = [
        (ProtocolWire::Messages, "messages"),
        (ProtocolWire::Responses, "responses"),
        (ProtocolWire::ChatCompletions, "chat-completions"),
    ];
    for (protocol, want) in cases {
        let json = serde_json::to_string(&protocol).unwrap();
        assert_eq!(json, format!("\"{want}\""), "case={want}");
    }
}

#[test]
fn absent_observation_fields_stay_absent() {
    let record = UsageRecordWire::new(
        "rec-2".to_owned(),
        1,
        "user-1".to_owned(),
        "dk-1".to_owned(),
        "uk-1".to_owned(),
        "sess-1".to_owned(),
        ProtocolWire::Messages,
        UsageStatusWire::Failed,
        5,
    );
    let json = serde_json::to_string(&record).unwrap();
    for field in [
        "model",
        "input_tokens",
        "cost_micro_usd",
        "first_byte_ms",
        "request_body",
        "response_body",
    ] {
        assert!(!json.contains(field), "case={field} json={json}");
    }
}

#[test]
fn status_uses_spec_wire_keys() {
    let cases = [
        (UsageStatusWire::Completed, "completed"),
        (UsageStatusWire::Incomplete, "incomplete"),
        (UsageStatusWire::Failed, "failed"),
    ];
    for (status, want) in cases {
        let json = serde_json::to_string(&status).unwrap();
        assert_eq!(json, format!("\"{want}\""), "case={want}");
    }
}

#[test]
fn report_request_round_trip() {
    let request = UsageReportRequest::new(sample_record());
    let json = serde_json::to_string(&request).unwrap();
    let back: UsageReportRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(back, request, "case=request-round-trip");
}

#[test]
fn empty_response_round_trip_and_additive() {
    let json = serde_json::to_string(&UsageReportResponse::default()).unwrap();
    assert_eq!(json, "{}", "case=empty-object");
    let parsed: UsageReportResponse = serde_json::from_str(r#"{"future":true}"#).unwrap();
    assert_eq!(parsed, UsageReportResponse::default(), "case=additive");
}

#[test]
fn record_tolerates_unknown_fields() {
    let mut value = serde_json::to_value(sample_record()).unwrap();
    value["future_field"] = serde_json::json!("x");
    let parsed: UsageRecordWire = serde_json::from_value(value).unwrap();
    assert_eq!(parsed, sample_record(), "case=additive");
}

#[test]
fn usage_record_request_body_round_trip() {
    let record = sample_record()
        .with_request_body(Some(r#"{"model":"gpt-5"}"#.to_owned()))
        .with_response_body(Some(r#"{"id":"resp-1"}"#.to_owned()));
    assert_eq!(record.request_body(), Some(r#"{"model":"gpt-5"}"#));
    assert_eq!(record.response_body(), Some(r#"{"id":"resp-1"}"#));
    let json = serde_json::to_string(&record).unwrap();
    let back: UsageRecordWire = serde_json::from_str(&json).unwrap();
    assert_eq!(back, record);
}

#[test]
fn usage_rollup_round_trip_and_empty_response() {
    let entry = UsageRollupEntryWire::new(
        "2026-12-17".to_owned(),
        "user-1".to_owned(),
        "dk-1".to_owned(),
        Some("gpt-5".to_owned()),
        ProtocolWire::Responses,
        5,
        4,
        100,
        200,
        10,
        20,
        30,
        450,
        2,
    )
    .with_provider("opencode-go")
    .with_extended_metrics(1, 1, 300, 4, 2400, 1800, 190, 3);
    let req = UsageRollupRequest::new("batch-1".to_owned(), vec![entry.clone()]);
    let json = serde_json::to_string(&req).unwrap();
    let back: UsageRollupRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(back, req);
    assert_eq!(back.batch_id(), "batch-1");
    assert_eq!(back.entries(), &[entry]);
    assert_eq!(back.entries()[0].provider(), "opencode-go");
    assert_eq!(back.entries()[0].incomplete_requests(), 1);
    assert_eq!(back.entries()[0].failed_requests(), 1);
    assert_eq!(back.entries()[0].first_byte_ms_sum(), 300);
    assert_eq!(back.entries()[0].first_byte_count(), 4);
    assert_eq!(back.entries()[0].total_ms_sum(), 2400);
    assert_eq!(back.entries()[0].gen_ms_sum(), 1800);
    assert_eq!(back.entries()[0].gen_output_tokens(), 190);
    assert_eq!(back.entries()[0].cost_known_requests(), 3);

    let resp_json = serde_json::to_string(&UsageRollupResponse::default()).unwrap();
    assert_eq!(resp_json, "{}");
    let parsed_resp: UsageRollupResponse = serde_json::from_str(r#"{"future":1}"#).unwrap();
    assert_eq!(parsed_resp, UsageRollupResponse::default());
}

#[test]
fn provider_defaults_when_omitted_and_round_trips() {
    let mut record_val = serde_json::to_value(sample_record()).unwrap();
    record_val.as_object_mut().unwrap().remove("provider");
    let parsed_record: UsageRecordWire = serde_json::from_value(record_val).unwrap();
    assert_eq!(parsed_record.provider(), "opencode-go");

    let custom = sample_record().with_provider("zen");
    assert_eq!(custom.provider(), "zen");
    let json = serde_json::to_string(&custom).unwrap();
    let back: UsageRecordWire = serde_json::from_str(&json).unwrap();
    assert_eq!(back.provider(), "zen");
}
