use super::*;

fn sample_snapshot() -> MeterSnapshotWire {
    MeterSnapshotWire::new(MeterStatusWire::Ok, 40, 1_700_100_000, 1_700_000_000).unwrap()
}

fn sample_request() -> PoolSyncRequest {
    let status = RuntimeKeyStatusWire::new(
        "uk-1".to_owned(),
        3,
        MetersWire::new(Some(sample_snapshot()), None, None),
    )
    .with_cooldown_until(Some(1_700_000_300))
    .with_last_failure(Some(FailureClassWire::RateLimited));
    PoolSyncRequest::new(vec![status])
}

fn sample_response() -> PoolSyncResponse {
    PoolSyncResponse::new(vec![
        AuthoritativeKeyWire::new(
            "uk-1".to_owned(),
            KeyMaterial::new("secret-key-material".to_owned()),
            false,
            Some(DisableCauseWire::InvalidCredential),
        )
        .with_clear_invalid_credential(true),
    ])
}

#[test]
fn key_material_debug_is_redacted() {
    let material = KeyMaterial::new("super-secret".to_owned());
    let debug = format!("{material:?}");
    assert!(
        !debug.contains("super-secret"),
        "case=redaction got={debug}"
    );
    assert!(debug.contains("redacted"), "case=marker got={debug}");
}

#[test]
fn authoritative_key_debug_never_leaks_material() {
    let response = sample_response();
    let debug = format!("{response:?}");
    assert!(
        !debug.contains("secret-key-material"),
        "case=response-redaction got={debug}"
    );
}

#[test]
fn meter_percent_validated() {
    let cases = [(100, true), (0, true), (101, false), (255, false)];
    for (percent, ok) in cases {
        let result = MeterSnapshotWire::new(MeterStatusWire::Ok, percent, 0, 0);
        assert_eq!(result.is_ok(), ok, "case=percent-{percent}");
    }
}

#[test]
fn meter_deserialize_rejects_over_100() {
    let raw = r#"{"status":"ok","percent":142,"resets_at_unix":0,"observed_at_unix":0}"#;
    let result = serde_json::from_str::<MeterSnapshotWire>(raw);
    assert!(result.is_err(), "case=percent-142");
}

#[test]
fn meter_round_trip() {
    let snapshot = sample_snapshot();
    let json = serde_json::to_string(&snapshot).unwrap();
    let back: MeterSnapshotWire = serde_json::from_str(&json).unwrap();
    assert_eq!(back, snapshot, "case=meter-round-trip");
}

#[test]
fn sync_request_round_trip() {
    let request = sample_request();
    let json = serde_json::to_string(&request).unwrap();
    let back: PoolSyncRequest = serde_json::from_str(&json).unwrap();
    assert_eq!(back, request, "case=request-round-trip");
    assert!(
        json.contains("rate_limited"),
        "case=failure-key json={json}"
    );
}

#[test]
fn sync_response_round_trip() {
    let response = sample_response();
    let json = serde_json::to_string(&response).unwrap();
    let back: PoolSyncResponse = serde_json::from_str(&json).unwrap();
    assert_eq!(back.keys(), response.keys(), "case=response-round-trip");
    assert!(
        json.contains("invalid_credential"),
        "case=cause-key json={json}"
    );
    assert!(
        json.contains("clear_invalid_credential"),
        "case=clear-key json={json}"
    );
}

#[test]
fn sync_response_serializes_material_as_string() {
    let json = serde_json::to_value(sample_response().keys()[0].material()).unwrap();
    assert_eq!(
        json,
        serde_json::json!("secret-key-material"),
        "case=material-wire"
    );
}

#[test]
fn absent_optional_fields_stay_absent() {
    let status = RuntimeKeyStatusWire::new("uk-1".to_owned(), 0, MetersWire::default());
    let json = serde_json::to_string(&status).unwrap();
    for field in [
        "cooldown_until_unix",
        "last_failure",
        "invalid_credential_observed_at_unix",
    ] {
        assert!(!json.contains(field), "case={field} json={json}");
    }
}

#[test]
fn invalid_credential_report_requires_observation_epoch() {
    let raw =
        r#"{"key_id":"uk-1","sticky_sessions":0,"meters":{},"last_failure":"invalid_credential"}"#;
    let parsed = serde_json::from_str::<RuntimeKeyStatusWire>(raw);
    assert!(parsed.is_err(), "case=missing-epoch-rejected");

    let raw = r#"{"key_id":"uk-1","sticky_sessions":0,"meters":{},"last_failure":"invalid_credential","invalid_credential_observed_at_unix":100}"#;
    let parsed = serde_json::from_str::<RuntimeKeyStatusWire>(raw).unwrap();
    assert_eq!(
        parsed.invalid_credential_observed_at_unix(),
        Some(100),
        "case=epoch-round-trip"
    );
}

#[test]
fn request_tolerates_unknown_fields() {
    let mut value = serde_json::to_value(sample_request()).unwrap();
    value["future_field"] = serde_json::json!(1);
    let parsed: PoolSyncRequest = serde_json::from_value(value).unwrap();
    assert_eq!(parsed, sample_request(), "case=additive");
}

#[test]
fn disable_cause_uses_spec_wire_keys() {
    let cases = [
        (DisableCauseWire::Manual, "manual"),
        (DisableCauseWire::InvalidCredential, "invalid_credential"),
    ];
    for (cause, want) in cases {
        let json = serde_json::to_string(&cause).unwrap();
        assert_eq!(json, format!("\"{want}\""), "case={want}");
    }
}

#[test]
fn authoritative_key_trace_enabled_defaults_false_and_round_trips() {
    let key = AuthoritativeKeyWire::new(
        "uk-1".to_owned(),
        KeyMaterial::new("secret".to_owned()),
        true,
        None,
    );
    assert!(!key.trace_enabled());

    let traced = key.with_trace_enabled(true);
    assert!(traced.trace_enabled());
    let json = serde_json::to_string(&traced).unwrap();
    let back: AuthoritativeKeyWire = serde_json::from_str(&json).unwrap();
    assert_eq!(back, traced);
    assert!(back.trace_enabled());

    let legacy_raw = r#"{"key_id":"uk-1","material":"secret","enabled":true}"#;
    let legacy: AuthoritativeKeyWire = serde_json::from_str(legacy_raw).unwrap();
    assert!(!legacy.trace_enabled());
    assert!(legacy.free_models_enabled());
}

#[test]
fn sync_response_carries_aliases_additively() {
    use crate::alias::AliasTargetWire;
    let response = PoolSyncResponse::new(vec![]).with_aliases(vec![AliasWire::new(
        "fast",
        vec![
            AliasTargetWire::new("opencode-go", "kimi-k3", 70),
            AliasTargetWire::new("deepseek", "deepseek-flash", 30).with_native_stop(false),
        ],
    )]);
    let json = serde_json::to_string(&response).unwrap();
    let back: PoolSyncResponse = serde_json::from_str(&json).unwrap();
    assert_eq!(back.aliases(), response.aliases(), "case=round-trip");
    assert_eq!(back.aliases().unwrap()[0].id(), "fast");
    assert_eq!(back.aliases().unwrap()[0].targets()[1].weight(), 30);
    assert!(!back.aliases().unwrap()[0].targets()[1].native_stop());

    // A console without the native-stop flag means upstream applies stops.
    let legacy: PoolSyncResponse = serde_json::from_str(
        r#"{"keys":[],"aliases":[{"id":"a","targets":[{"provider":"p","model":"m","weight":1}]}]}"#,
    )
    .unwrap();
    assert!(legacy.aliases().unwrap()[0].targets()[0].native_stop());

    // A response from a console without alias support omits the field and
    // must keep the proxy's last-known table.
    let legacy: PoolSyncResponse = serde_json::from_str(r#"{"keys":[]}"#).unwrap();
    assert!(legacy.aliases().is_none(), "case=legacy-absent");
    let absent = serde_json::to_string(&PoolSyncResponse::new(vec![])).unwrap();
    assert!(!absent.contains("aliases"), "case=absent-not-serialized");
    // Present-empty is authoritative emptiness and serializes explicitly.
    let empty = serde_json::to_string(&PoolSyncResponse::new(vec![]).with_aliases(vec![])).unwrap();
    assert!(empty.contains(r#""aliases":[]"#), "case=empty-serialized");
}

#[test]
fn runtime_status_models_survive_roundtrip() {
    let status = RuntimeKeyStatusWire::new("key".to_owned(), 0, MetersWire::new(None, None, None))
        .with_models(vec![crate::PricedModelWire {
            id: "deepseek-flash".to_owned(),
            name: Some("DeepSeek-V4.1-Flash".to_owned()),
            input: Some(crate::PriceRateWire {
                peak: "0.30".to_owned(),
                offpeak: Some("0.15".to_owned()),
            }),
            cache_read: None,
            output: Some(crate::PriceRateWire {
                peak: "1.20".to_owned(),
                offpeak: None,
            }),
        }]);
    let json = serde_json::to_string(&PoolSyncRequest::new(vec![status.clone()])).expect("ser");
    let back: PoolSyncRequest = serde_json::from_str(&json).expect("de");
    let models = back.keys()[0].models();
    assert_eq!(models.len(), 1, "case=models survive the roundtrip");
    assert_eq!(models[0].id, "deepseek-flash");
    assert_eq!(
        models[0]
            .input
            .as_ref()
            .and_then(|rate| rate.offpeak.as_deref()),
        Some("0.15"),
        "case=offpeak survives"
    );
}
