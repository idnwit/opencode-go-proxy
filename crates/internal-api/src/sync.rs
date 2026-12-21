//! Wire types for `POST /proxy/pool/sync`: the proxy reports per-key
//! runtime status and meter snapshots upstream; the console service returns
//! the authoritative key set including key material and operator enablement.
//! Key material crosses this channel only over TLS or loopback.

use serde::{Deserialize, Serialize};

use crate::WireError;
use crate::alias::AliasWire;

/// Upstream key material in wire form.
///
/// A secret type: `Debug` is redacted and `Display` is never implemented.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct KeyMaterial {
    value: String,
}

impl KeyMaterial {
    /// Creates a redacting key material wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns the plaintext for upstream authentication only.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl std::fmt::Debug for KeyMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyMaterial(<redacted>)")
    }
}

/// Why an upstream attempt failed before the first response byte.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureClassWire {
    /// Upstream returned 429.
    RateLimited,
    /// Upstream returned a 5xx response.
    ServerError,
    /// The connection or transport failed.
    Network,
    /// Upstream rejected the credential with 401 or 403.
    InvalidCredential,
}

/// Health of one upstream quota meter.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeterStatusWire {
    /// The meter accepts traffic.
    Ok,
    /// The meter is rate-limited.
    RateLimited,
}

/// One upstream quota meter observation in wire form.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct MeterSnapshotWire {
    status: MeterStatusWire,
    percent: u8,
    resets_at_unix: u64,
    observed_at_unix: u64,
}

impl MeterSnapshotWire {
    /// Creates one meter observation; `percent` must not exceed 100.
    pub fn new(
        status: MeterStatusWire,
        percent: u8,
        resets_at_unix: u64,
        observed_at_unix: u64,
    ) -> Result<Self, WireError> {
        if percent > 100 {
            return Err(WireError::InvalidMeterPercent);
        }
        Ok(Self {
            status,
            percent,
            resets_at_unix,
            observed_at_unix,
        })
    }

    /// Returns the meter health.
    pub fn status(&self) -> MeterStatusWire {
        self.status
    }
    /// Returns the upstream-reported percentage, at most 100.
    pub fn percent(&self) -> u8 {
        self.percent
    }
    /// Returns the meter reset instant.
    pub fn resets_at_unix(&self) -> u64 {
        self.resets_at_unix
    }
    /// Returns when the proxy observed the meter.
    pub fn observed_at_unix(&self) -> u64 {
        self.observed_at_unix
    }
}

impl<'de> Deserialize<'de> for MeterSnapshotWire {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            status: MeterStatusWire,
            percent: u8,
            resets_at_unix: u64,
            observed_at_unix: u64,
        }
        let raw = Raw::deserialize(deserializer)?;
        MeterSnapshotWire::new(
            raw.status,
            raw.percent,
            raw.resets_at_unix,
            raw.observed_at_unix,
        )
        .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AvailabilityWire {
    pub available: bool,
    pub observed_at_unix: u64,
    pub balances: Vec<(String, String)>,
}

/// Rolling, weekly, and monthly upstream meter observations; absent meters are unknown.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct MetersWire {
    #[serde(skip_serializing_if = "Option::is_none")]
    rolling: Option<MeterSnapshotWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    weekly: Option<MeterSnapshotWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    monthly: Option<MeterSnapshotWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    availability: Option<AvailabilityWire>,
}

impl MetersWire {
    pub fn with_availability(mut self, availability: Option<AvailabilityWire>) -> Self {
        self.availability = availability;
        self
    }

    pub fn availability(&self) -> Option<&AvailabilityWire> {
        self.availability.as_ref()
    }

    /// Creates a meter set; absent meters are unknown.
    pub fn new(
        rolling: Option<MeterSnapshotWire>,
        weekly: Option<MeterSnapshotWire>,
        monthly: Option<MeterSnapshotWire>,
    ) -> Self {
        Self {
            rolling,
            weekly,
            monthly,
            availability: None,
        }
    }

    /// Returns the rolling meter.
    pub fn rolling(&self) -> Option<&MeterSnapshotWire> {
        self.rolling.as_ref()
    }
    /// Returns the weekly meter.
    pub fn weekly(&self) -> Option<&MeterSnapshotWire> {
        self.weekly.as_ref()
    }
    /// Returns the monthly meter.
    pub fn monthly(&self) -> Option<&MeterSnapshotWire> {
        self.monthly.as_ref()
    }
}

/// One rate dimension of a model's display pricing on the wire: exact
/// decimal lexemes in USD per million tokens, optionally split peak/off-peak
/// (`docs/specs/core/08-provider-routing.md` priced-model catalog).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PriceRateWire {
    /// The peak or only rate lexeme.
    pub peak: String,
    /// The off-peak rate lexeme, when the dimension splits by hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offpeak: Option<String>,
}

/// One normalized catalog model entry for display. Entries are display data
/// only; selection, routing, and metering never read them.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct PricedModelWire {
    /// The provider-native model id.
    pub id: String,
    /// The display name, when the catalog carries one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Non-cached or cache-miss input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<PriceRateWire>,
    /// Cache-read input rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read: Option<PriceRateWire>,
    /// Output rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<PriceRateWire>,
}

/// Per-key runtime status the proxy reports upstream in the sync request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct RuntimeKeyStatusWire {
    key_id: String,
    sticky_sessions: u64,
    meters: MetersWire,
    #[serde(skip_serializing_if = "Option::is_none")]
    cooldown_until_unix: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    last_failure: Option<FailureClassWire>,
    #[serde(skip_serializing_if = "Option::is_none")]
    invalid_credential_observed_at_unix: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    models: Vec<PricedModelWire>,
}

impl RuntimeKeyStatusWire {
    /// Creates one runtime status report; cooldown and last failure attach with builders.
    pub fn new(key_id: String, sticky_sessions: u64, meters: MetersWire) -> Self {
        Self {
            key_id,
            sticky_sessions,
            meters,
            cooldown_until_unix: None,
            last_failure: None,
            invalid_credential_observed_at_unix: None,
            models: Vec::new(),
        }
    }

    /// Attaches the priced-model catalog entries observed for this key.
    pub fn with_models(mut self, models: Vec<PricedModelWire>) -> Self {
        self.models = models;
        self
    }

    /// Returns the priced-model catalog entries reported for this key.
    pub fn models(&self) -> &[PricedModelWire] {
        &self.models
    }

    /// Attaches the cooldown expiry instant when the key is cooling.
    pub fn with_cooldown_until(mut self, until: Option<u64>) -> Self {
        self.cooldown_until_unix = until;
        self
    }

    /// Attaches the class of the most recent failure when one was observed.
    pub fn with_last_failure(mut self, failure: Option<FailureClassWire>) -> Self {
        self.last_failure = failure;
        self
    }

    /// Attaches when the invalid-credential failure was observed.
    pub fn with_invalid_credential_observed_at(mut self, instant: Option<u64>) -> Self {
        self.invalid_credential_observed_at_unix = instant;
        self
    }

    /// Returns the opaque upstream key id.
    pub fn key_id(&self) -> &str {
        &self.key_id
    }
    /// Returns the number of live sticky mappings.
    pub fn sticky_sessions(&self) -> u64 {
        self.sticky_sessions
    }
    /// Returns the latest meter snapshots.
    pub fn meters(&self) -> &MetersWire {
        &self.meters
    }
    /// Returns the cooldown expiry instant when the key is cooling.
    pub fn cooldown_until_unix(&self) -> Option<u64> {
        self.cooldown_until_unix
    }
    /// Returns the class of the most recent failure when one was observed.
    pub fn last_failure(&self) -> Option<FailureClassWire> {
        self.last_failure
    }
    /// Returns when the invalid-credential failure was observed.
    pub fn invalid_credential_observed_at_unix(&self) -> Option<u64> {
        self.invalid_credential_observed_at_unix
    }
}

impl<'de> Deserialize<'de> for RuntimeKeyStatusWire {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            key_id: String,
            sticky_sessions: u64,
            meters: MetersWire,
            cooldown_until_unix: Option<u64>,
            last_failure: Option<FailureClassWire>,
            invalid_credential_observed_at_unix: Option<u64>,
            #[serde(default)]
            models: Vec<PricedModelWire>,
        }
        let raw = Raw::deserialize(deserializer)?;
        if raw.last_failure == Some(FailureClassWire::InvalidCredential)
            && raw.invalid_credential_observed_at_unix.is_none()
        {
            return Err(serde::de::Error::custom(
                "invalid_credential failure requires invalid_credential_observed_at_unix",
            ));
        }
        Ok(
            RuntimeKeyStatusWire::new(raw.key_id, raw.sticky_sessions, raw.meters)
                .with_cooldown_until(raw.cooldown_until_unix)
                .with_last_failure(raw.last_failure)
                .with_invalid_credential_observed_at(raw.invalid_credential_observed_at_unix)
                .with_models(raw.models),
        )
    }
}

/// Request of `POST /proxy/pool/sync`: runtime status of every pool key.
///
/// The ops-counter payload of docs/specs/core/06-account-service.md sync
/// rule 3 is additive-optional: receivers that predate it ignore it and
/// proxies that predate it omit it, so neither side breaks the other.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PoolSyncRequest {
    keys: Vec<RuntimeKeyStatusWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ops: Option<crate::OpsReportWire>,
}

impl PoolSyncRequest {
    /// Creates a sync request from per-key runtime status reports.
    pub fn new(keys: Vec<RuntimeKeyStatusWire>) -> Self {
        Self { keys, ops: None }
    }

    /// Attaches the cumulative ops-counter payload of this sync round.
    pub fn with_ops(mut self, ops: Option<crate::OpsReportWire>) -> Self {
        self.ops = ops;
        self
    }

    /// Returns the per-key runtime reports.
    pub fn keys(&self) -> &[RuntimeKeyStatusWire] {
        &self.keys
    }

    /// Returns the cumulative ops-counter payload when the proxy reported it.
    pub fn ops(&self) -> Option<&crate::OpsReportWire> {
        self.ops.as_ref()
    }
}

/// Why the console service holds a key disabled.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisableCauseWire {
    /// An operator disabled the key.
    Manual,
    /// Upstream rejected the credential itself; latched until explicit re-enable.
    InvalidCredential,
}

/// One authoritative key entry the console service returns in pool sync.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct AuthoritativeKeyWire {
    key_id: String,
    material: KeyMaterial,
    #[serde(default = "default_provider")]
    provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    config_json: Option<String>,
    enabled: bool,
    #[serde(default = "default_true")]
    free_models_enabled: bool,
    #[serde(default)]
    trace_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    disable_cause: Option<DisableCauseWire>,
    #[serde(default, skip_serializing_if = "is_false")]
    clear_invalid_credential: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn default_true() -> bool {
    true
}

fn default_provider() -> String {
    "opencode-go".to_owned()
}

impl AuthoritativeKeyWire {
    /// Creates one authoritative key entry.
    pub fn new(
        key_id: String,
        material: KeyMaterial,
        enabled: bool,
        disable_cause: Option<DisableCauseWire>,
    ) -> Self {
        Self {
            key_id,
            material,
            provider: default_provider(),
            config_json: None,
            enabled,
            free_models_enabled: true,
            trace_enabled: false,
            disable_cause,
            clear_invalid_credential: false,
        }
    }

    /// Sets the provider id this key serves.
    pub fn with_provider(mut self, provider: String) -> Self {
        self.provider = provider;
        self
    }

    /// Sets the provider-specific config JSON document.
    pub fn with_config_json(mut self, config_json: Option<String>) -> Self {
        self.config_json = config_json;
        self
    }

    /// Sets whether the key may be used for free-tier models.
    pub fn with_free_models_enabled(mut self, enabled: bool) -> Self {
        self.free_models_enabled = enabled;
        self
    }

    /// Sets whether request tracing is enabled for this upstream key.
    pub fn with_trace_enabled(mut self, enabled: bool) -> Self {
        self.trace_enabled = enabled;
        self
    }

    /// Marks that the proxy must clear a local invalid-credential latch.
    pub fn with_clear_invalid_credential(mut self, clear: bool) -> Self {
        self.clear_invalid_credential = clear;
        self
    }

    /// Returns the opaque upstream key id.
    pub fn key_id(&self) -> &str {
        &self.key_id
    }
    /// Returns the key material; handle as a secret.
    pub fn material(&self) -> &KeyMaterial {
        &self.material
    }
    /// Returns the provider id this key serves.
    pub fn provider(&self) -> &str {
        &self.provider
    }
    /// Returns the provider-specific config JSON document, when configured.
    pub fn config_json(&self) -> Option<&str> {
        self.config_json.as_deref()
    }
    /// Returns operator enablement.
    pub fn enabled(&self) -> bool {
        self.enabled
    }
    /// Returns whether the key may be used for free-tier models.
    pub fn free_models_enabled(&self) -> bool {
        self.free_models_enabled
    }
    /// Returns whether request tracing is enabled for this upstream key.
    pub fn trace_enabled(&self) -> bool {
        self.trace_enabled
    }
    /// Returns why the key is disabled, when it is.
    pub fn disable_cause(&self) -> Option<DisableCauseWire> {
        self.disable_cause
    }
    /// Returns whether the proxy must clear a local invalid-credential latch.
    pub fn clear_invalid_credential(&self) -> bool {
        self.clear_invalid_credential
    }
}

/// Response of `POST /proxy/pool/sync`: the full authoritative key set.
///
/// The proxy reconciles its runtime pool to exactly this set; runtime cooldown
/// is never part of it because cooldown is purely proxy state.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct PoolSyncResponse {
    keys: Vec<AuthoritativeKeyWire>,
    /// Key ids the operator asked to refresh now (`docs/specs/core/
    /// 06-account-service.md` refresh-on-demand): additive-optional, so
    /// receivers and proxies of different versions never break each other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    meter_refresh: Vec<String>,
    /// The authoritative model-alias set (`docs/specs/core/10-model-aliases.md`):
    /// additive-optional on the wire. `None` means a peer without alias support
    /// and keeps the proxy's last-known table; `Some(empty)` is authoritative
    /// emptiness and clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aliases: Option<Vec<AliasWire>>,
}

impl PoolSyncResponse {
    /// Creates a sync response carrying the full authoritative key set.
    pub fn new(keys: Vec<AuthoritativeKeyWire>) -> Self {
        Self {
            keys,
            meter_refresh: Vec::new(),
            aliases: None,
        }
    }

    /// Attaches the meter-refresh requests consumed this round.
    pub fn with_meter_refresh(mut self, key_ids: Vec<String>) -> Self {
        self.meter_refresh = key_ids;
        self
    }

    /// Attaches the authoritative model-alias set.
    pub fn with_aliases(mut self, aliases: Vec<AliasWire>) -> Self {
        self.aliases = Some(aliases);
        self
    }

    /// Returns the authoritative key entries.
    pub fn keys(&self) -> &[AuthoritativeKeyWire] {
        &self.keys
    }

    /// Returns the key ids whose meters the proxy should poll immediately.
    pub fn meter_refresh(&self) -> &[String] {
        &self.meter_refresh
    }

    /// Returns the authoritative model-alias set when the peer carries one.
    pub fn aliases(&self) -> Option<&[AliasWire]> {
        self.aliases.as_deref()
    }
}

#[cfg(test)]
mod tests {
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
        let raw = r#"{"key_id":"uk-1","sticky_sessions":0,"meters":{},"last_failure":"invalid_credential"}"#;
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
                AliasTargetWire::new("deepseek", "deepseek-flash", 30),
            ],
        )]);
        let json = serde_json::to_string(&response).unwrap();
        let back: PoolSyncResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(back.aliases(), response.aliases(), "case=round-trip");
        assert_eq!(back.aliases().unwrap()[0].id(), "fast");
        assert_eq!(back.aliases().unwrap()[0].targets()[1].weight(), 30);

        // A response from a console without alias support omits the field and
        // must keep the proxy's last-known table.
        let legacy: PoolSyncResponse = serde_json::from_str(r#"{"keys":[]}"#).unwrap();
        assert!(legacy.aliases().is_none(), "case=legacy-absent");
        let absent = serde_json::to_string(&PoolSyncResponse::new(vec![])).unwrap();
        assert!(!absent.contains("aliases"), "case=absent-not-serialized");
        // Present-empty is authoritative emptiness and serializes explicitly.
        let empty =
            serde_json::to_string(&PoolSyncResponse::new(vec![]).with_aliases(vec![])).unwrap();
        assert!(empty.contains(r#""aliases":[]"#), "case=empty-serialized");
    }

    #[test]
    fn runtime_status_models_survive_roundtrip() {
        let status =
            RuntimeKeyStatusWire::new("key".to_owned(), 0, MetersWire::new(None, None, None))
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
}
