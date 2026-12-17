//! Wire types for `POST /proxy/auth/validate`: the proxy validates one
//! downstream key hash synchronously before any upstream contact and receives
//! the principal plus the quota verdict.

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::WireError;

/// The SHA-256 hash of a downstream key; plaintext never crosses the wire.
///
/// On the wire this is exactly 64 lowercase hex characters.
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
pub struct KeyHash {
    bytes: [u8; 32],
}

impl KeyHash {
    /// Creates a digest wrapper from exactly 32 bytes.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self { bytes }
    }

    /// Parses the wire hex form: exactly 64 lowercase hex characters.
    pub fn from_hex(value: &str) -> Result<Self, WireError> {
        let valid_shape = value.len() == 64
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !valid_shape {
            return Err(WireError::InvalidKeyHash);
        }
        let mut bytes = [0u8; 32];
        for (chunk, byte) in value.as_bytes().chunks(2).zip(bytes.iter_mut()) {
            let high = hex_digit(chunk[0]);
            let low = hex_digit(chunk[1]);
            *byte = (high << 4) | low;
        }
        Ok(Self { bytes })
    }

    /// Returns the digest bytes.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.bytes
    }

    /// Returns the lowercase hex wire form.
    pub fn as_hex(&self) -> String {
        let mut out = String::with_capacity(64);
        for byte in self.bytes {
            out.push_str(&format!("{byte:02x}"));
        }
        out
    }
}

fn hex_digit(b: u8) -> u8 {
    match b {
        b'0'..=b'9' => b - b'0',
        _ => b - b'a' + 10,
    }
}

impl std::fmt::Debug for KeyHash {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeyHash(<redacted>)")
    }
}

impl Serialize for KeyHash {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.as_hex())
    }
}

impl<'de> Deserialize<'de> for KeyHash {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::from_hex(&value).map_err(serde::de::Error::custom)
    }
}

/// Request of `POST /proxy/auth/validate`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ValidateRequest {
    key_hash: KeyHash,
    /// The model id of the incoming inference request, enabling
    /// enforcement of per-model quota dimensions.
    model: String,
}

impl ValidateRequest {
    /// Creates a validation request for one downstream key hash and model.
    pub fn new(key_hash: KeyHash, model: impl Into<String>) -> Self {
        Self {
            key_hash,
            model: model.into(),
        }
    }

    /// Returns the model id of the incoming inference request.
    pub fn model(&self) -> &str {
        &self.model
    }

    /// Returns the SHA-256 hash of the downstream key.
    pub fn key_hash(&self) -> &KeyHash {
        &self.key_hash
    }
}

/// The quota verdict computed by the console service for one request.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum QuotaVerdict {
    /// Every finite applicable dimension has remaining capacity.
    Allow,
    /// At least one finite applicable dimension is exhausted.
    Deny {
        /// The wire key of the exhausted dimension, as in quota policies.
        dimension: String,
        /// The UTC Unix reset instant of the exhausted dimension.
        resets_at_unix: u64,
    },
}

/// Response of `POST /proxy/auth/validate`.
///
/// A known key carries its principal, enablement, and quota verdict; unknown
/// or revoked keys carry nothing, so the proxy can reject `401` without ever
/// learning account internals.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ValidateResponse {
    /// The key hash matches a downstream key.
    Known {
        /// The internal member id owning the key.
        user_id: String,
        /// The downstream key id, supporting key rotation.
        downstream_key_id: String,
        /// Operator enablement of the key; disabled keys reject `401`.
        enabled: bool,
        /// The quota verdict for the requested usage.
        quota: QuotaVerdict,
        /// Whether request tracing is enabled for this principal or key.
        #[serde(default)]
        trace_enabled: bool,
    },
    /// The key hash matches no downstream key.
    UnknownKey,
}

impl ValidateResponse {
    /// Creates the response for a known downstream key.
    pub fn known(
        user_id: String,
        downstream_key_id: String,
        enabled: bool,
        quota: QuotaVerdict,
    ) -> Self {
        Self::Known {
            user_id,
            downstream_key_id,
            enabled,
            quota,
            trace_enabled: false,
        }
    }

    /// Sets whether request tracing is enabled for a known key.
    pub fn with_trace_enabled(mut self, enabled: bool) -> Self {
        if let Self::Known {
            ref mut trace_enabled,
            ..
        } = self
        {
            *trace_enabled = enabled;
        }
        self
    }

    /// Returns whether request tracing is enabled; always `false` for unknown keys.
    pub fn trace_enabled(&self) -> bool {
        match self {
            Self::Known { trace_enabled, .. } => *trace_enabled,
            Self::UnknownKey => false,
        }
    }

    /// Creates the response for an unknown or revoked key.
    pub fn unknown_key() -> Self {
        Self::UnknownKey
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_hash_hex_round_trip() {
        let hash = KeyHash::from_bytes([0xab; 32]);
        let hex = hash.as_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(KeyHash::from_hex(&hex), Ok(hash));
    }

    #[test]
    fn key_hash_rejects_bad_shapes() {
        for case in ["", "ab", &"0".repeat(63), &"0".repeat(65)] {
            assert_eq!(
                KeyHash::from_hex(case),
                Err(WireError::InvalidKeyHash),
                "case={case}"
            );
        }
        let uppercase = "A".repeat(64);
        assert_eq!(
            KeyHash::from_hex(&uppercase),
            Err(WireError::InvalidKeyHash),
            "case=uppercase"
        );
        let non_hex = "g".repeat(64);
        assert_eq!(
            KeyHash::from_hex(&non_hex),
            Err(WireError::InvalidKeyHash),
            "case=non-hex"
        );
    }

    #[test]
    fn key_hash_debug_is_redacted() {
        let hash = KeyHash::from_bytes([0xab; 32]);
        let debug = format!("{hash:?}");
        assert!(!debug.contains("abab"), "case=redaction got={debug}");
        assert!(debug.contains("redacted"), "case=marker got={debug}");
    }

    #[test]
    fn validate_request_serializes_hex_hash() {
        let request = ValidateRequest::new(KeyHash::from_bytes([0u8; 32]), "muse-large");
        let json = serde_json::to_value(&request).unwrap();
        assert_eq!(
            json["key_hash"],
            serde_json::json!("0".repeat(64)),
            "case=hex-wire"
        );
    }

    #[test]
    fn validate_request_deserialize_rejects_bad_hash() {
        let raw = r#"{"key_hash":"not-hex"}"#;
        let result = serde_json::from_str::<ValidateRequest>(raw);
        assert!(result.is_err(), "case=bad-hash");
    }

    #[test]
    fn validate_response_known_round_trip() {
        let response = ValidateResponse::known(
            "user-1".to_owned(),
            "key-1".to_owned(),
            true,
            QuotaVerdict::Deny {
                dimension: "tokens.total".to_owned(),
                resets_at_unix: 1_700_000_000,
            },
        );
        let json = serde_json::to_string(&response).unwrap();
        let back: ValidateResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(back, response, "case=known-round-trip");
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["outcome"], "known", "case=outcome-tag");
        assert_eq!(value["quota"]["verdict"], "deny", "case=verdict-tag");
    }

    #[test]
    fn validate_response_unknown_round_trip() {
        let response = ValidateResponse::unknown_key();
        let json = serde_json::to_string(&response).unwrap();
        let back: ValidateResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(back, response, "case=unknown-round-trip");
    }

    #[test]
    fn response_tolerates_unknown_fields() {
        let raw = r#"{"outcome":"unknown_key","future_field":42}"#;
        let parsed: ValidateResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed, ValidateResponse::UnknownKey, "case=additive");
    }

    #[test]
    fn validate_response_trace_enabled_defaults_false_and_round_trips() {
        let base = ValidateResponse::known(
            "user-1".to_owned(),
            "key-1".to_owned(),
            true,
            QuotaVerdict::Allow,
        );
        assert!(!base.trace_enabled());
        assert!(!ValidateResponse::unknown_key().trace_enabled());

        let traced = base.clone().with_trace_enabled(true);
        assert!(traced.trace_enabled());
        let json = serde_json::to_string(&traced).unwrap();
        let back: ValidateResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(back, traced);
        assert!(back.trace_enabled());

        let legacy_raw = r#"{"outcome":"known","user_id":"u","downstream_key_id":"k","enabled":true,"quota":{"verdict":"allow"}}"#;
        let legacy: ValidateResponse = serde_json::from_str(legacy_raw).unwrap();
        assert!(!legacy.trace_enabled());
    }
}
