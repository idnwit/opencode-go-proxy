//! Authoritative key entries returned by the console service.

use serde::{Deserialize, Serialize};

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
