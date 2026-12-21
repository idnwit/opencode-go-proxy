//! Upstream-key persistence port and stored key record.

use std::fmt;

use ocp_kernel_keypool::{DisableReason, KeyId};

use crate::StorageError;

/// Stored upstream key material, visible only inside the persistence boundary.
pub struct UpstreamKeySecret {
    value: String,
}

impl UpstreamKeySecret {
    /// Creates a redacting stored-secret wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns key material only for construction of the matching upstream client credential.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for UpstreamKeySecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("UpstreamKeySecret(<redacted>)")
    }
}

/// The legacy provider attribution for keys created before explicit
/// multi-provider key metadata (`docs/specs/core/08-provider-routing.md`).
pub const DEFAULT_PROVIDER_ID: &str = "opencode-go";

/// Persistent upstream-key configuration; runtime cooldown state is not persisted.
pub struct StoredUpstreamKey {
    id: KeyId,
    secret: UpstreamKeySecret,
    provider: String,
    config_json: Option<String>,
    enabled: bool,
    free_models_enabled: bool,
    trace_enabled: bool,
    created_at_unix: u64,
    last_enabled_at_unix: u64,
    disable_cause: Option<DisableReason>,
}

impl StoredUpstreamKey {
    /// Creates a stored upstream-key record.
    ///
    /// A record created enabled treats creation as its initial enablement
    /// and carries no disable cause. A record created disabled has never
    /// been enabled (`0`) and defaults to the manual disable cause.
    pub fn new(id: KeyId, secret: UpstreamKeySecret, enabled: bool, created_at_unix: u64) -> Self {
        Self {
            id,
            secret,
            provider: DEFAULT_PROVIDER_ID.to_owned(),
            config_json: None,
            enabled,
            free_models_enabled: true,
            trace_enabled: false,
            created_at_unix,
            last_enabled_at_unix: if enabled { created_at_unix } else { 0 },
            disable_cause: if enabled {
                None
            } else {
                Some(DisableReason::Manual)
            },
        }
    }

    /// Overrides the provider id; defaults to [`DEFAULT_PROVIDER_ID`].
    pub fn with_provider(mut self, provider: String) -> Self {
        self.provider = provider;
        self
    }

    /// Overrides the provider-specific config JSON document
    /// (`docs/specs/core/08-provider-routing.md` per-key config rule).
    pub fn with_config_json(mut self, config_json: Option<String>) -> Self {
        self.config_json = config_json;
        self
    }

    /// Overrides whether the key may be used for free-tier models.
    pub fn with_free_models_enabled(mut self, enabled: bool) -> Self {
        self.free_models_enabled = enabled;
        self
    }

    /// Overrides whether request/response tracing is enabled for this key.
    pub fn with_trace_enabled(mut self, enabled: bool) -> Self {
        self.trace_enabled = enabled;
        self
    }

    /// Overrides the last-enablement instant when copying an existing record.
    pub fn with_last_enabled_at_unix(mut self, instant: u64) -> Self {
        self.last_enabled_at_unix = instant;
        self
    }

    /// Overrides the disable cause when copying an existing record.
    ///
    /// Enabled records never carry a cause; disabled records default to
    /// [`DisableReason::Manual`] when the supplied cause is absent.
    pub fn with_disable_cause(mut self, cause: Option<DisableReason>) -> Self {
        self.disable_cause = if self.enabled {
            None
        } else {
            Some(cause.unwrap_or(DisableReason::Manual))
        };
        self
    }

    /// Returns the opaque key id.
    pub fn id(&self) -> &KeyId {
        &self.id
    }
    /// Returns the stored credential.
    pub fn secret(&self) -> &UpstreamKeySecret {
        &self.secret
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
    /// Returns whether request/response tracing is enabled for this key.
    pub fn trace_enabled(&self) -> bool {
        self.trace_enabled
    }
    /// Returns creation time.
    pub fn created_at_unix(&self) -> u64 {
        self.created_at_unix
    }
    /// Returns the most recent instant at which the key became enabled.
    ///
    /// Zero means the key has never been enabled. Disable operations do not
    /// overwrite this instant: invalid-credential latch recovery compares a
    /// proxy failure observation against the last *re-enable*, not against
    /// any later disable.
    pub fn last_enabled_at_unix(&self) -> u64 {
        self.last_enabled_at_unix
    }
    /// Returns why a disabled key is disabled; enabled keys carry none.
    pub fn disable_cause(&self) -> Option<DisableReason> {
        self.disable_cause
    }
}

/// Upstream-key persistence port.
pub trait KeyPoolStore {
    /// Lists configured upstream keys in deterministic order.
    fn list_upstream_keys(
        &self,
    ) -> impl Future<Output = Result<Vec<StoredUpstreamKey>, StorageError>> + Send;
    /// Creates or replaces one upstream key record.
    ///
    /// Key material is unique across the pool: storing a secret already held
    /// under a different id fails with [`StorageError::Conflict`], atomically
    /// with the write. Re-upserting the same id replaces the record, keeping
    /// seeding and retries idempotent, and carries the record's disable cause.
    fn upsert_upstream_key(
        &self,
        key: &StoredUpstreamKey,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Creates or replaces a batch of upstream key records atomically.
    ///
    /// Validates key-material uniqueness across existing records and within
    /// the batch relative to the original state. Duplicate ids or secrets
    /// conflict with [`StorageError::Conflict`] and mutate nothing. All writes
    /// apply in one transaction or critical section.
    fn upsert_upstream_keys(
        &self,
        keys: &[StoredUpstreamKey],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets operator-controlled key enablement.
    ///
    /// `now_unix` is the mutation instant supplied by the calling service.
    /// When `enabled` is true it becomes the record's last-enablement
    /// instant and clears any disable cause; disabling records cause
    /// [`DisableReason::Manual`] and preserves the prior instant so recovery
    /// logic can compare failures against the last re-enable. The absent key
    /// fails with [`StorageError::NotFound`].
    fn set_upstream_key_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
        now_unix: u64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether the key may be used for free-tier models.
    ///
    /// The absent key fails with [`StorageError::NotFound`].
    fn set_upstream_key_free_models_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Sets whether request/response tracing is enabled for this upstream key.
    ///
    /// The absent key fails with [`StorageError::NotFound`].
    fn set_upstream_key_trace_enabled(
        &self,
        id: &KeyId,
        enabled: bool,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Latches an invalid-credential disable for one key.
    ///
    /// Atomically and conditionally sets an enabled key disabled with cause
    /// [`DisableReason::InvalidCredential`] when `observed_at_unix` is newer
    /// than its last-enablement instant; it preserves that instant. A stale
    /// observation no-ops success. A key already disabled keeps its existing
    /// cause (manual is authoritative; invalid-credential is idempotent) and
    /// no-ops success. The absent key fails with [`StorageError::NotFound`].
    fn latch_invalid_credential(
        &self,
        id: &KeyId,
        observed_at_unix: u64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Deletes one upstream key record by id.
    ///
    /// The absent key fails with [`StorageError::NotFound`].
    fn delete_upstream_key(
        &self,
        id: &KeyId,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
}
