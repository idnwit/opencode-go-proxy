//! Copying helpers for kernel types.
//!
//! Kernel invariant types do not implement `Clone`: copies are rebuilt through
//! their validated constructors from getter values. Reconstruction of an
//! already valid value cannot fail; the error paths exist only because the
//! constructors are fallible in general.

use ocp_kernel_accounts::{DownstreamToken, Team};
use ocp_kernel_metering::{Attribution, UsageRecord, UsageRecordId};
use ocp_kernel_quota::QuotaPolicy;
use ocp_storage_contract::{StorageError, StoredUpstreamKey, UpstreamKeySecret};

/// Copies a quota policy dimension by dimension.
pub(crate) fn policy(source: &QuotaPolicy) -> QuotaPolicy {
    QuotaPolicy::from_dimensions(
        source
            .iter()
            .map(|(dimension, bound)| (dimension.clone(), *bound))
            .collect(),
    )
}

/// Copies token metadata.
pub(crate) fn token(source: &DownstreamToken) -> DownstreamToken {
    DownstreamToken::new(
        source.id().clone(),
        source.owner().clone(),
        source.name().clone(),
        *source.hash(),
        source.status(),
        source.created_at_unix(),
        source.last_used_at_unix(),
    )
    .with_trace_enabled(source.trace_enabled())
}

/// Copies a team, including its allocation policy.
pub(crate) fn team(source: &Team) -> Result<Team, StorageError> {
    Team::new(
        source.id().clone(),
        source.name().to_owned(),
        policy(source.policy()),
        source.created_at_unix(),
    )
    .map_err(|_| StorageError::InvalidInput)
}

/// Copies a stored upstream key record.
pub(crate) fn upstream_key(source: &StoredUpstreamKey) -> StoredUpstreamKey {
    StoredUpstreamKey::new(
        source.id().clone(),
        UpstreamKeySecret::new(source.secret().expose().to_owned()),
        source.enabled(),
        source.created_at_unix(),
    )
    .with_provider(source.provider().to_owned())
    .with_config_json(source.config_json().map(str::to_owned))
    .with_free_models_enabled(source.free_models_enabled())
    .with_trace_enabled(source.trace_enabled())
    .with_last_enabled_at_unix(source.last_enabled_at_unix())
    .with_disable_cause(source.disable_cause())
}

/// Copies one usage record through the flat record constructor.
///
/// Every field visible through the record's getters is carried over,
/// including an absent model, matching the SQLite adapter's round-trip.
pub(crate) fn usage_record(source: &UsageRecord) -> UsageRecord {
    UsageRecord::from_parts(
        UsageRecordId::new(source.id().as_str()),
        source.timestamp_unix_ms(),
        Attribution::new(
            source.attribution().user_id().clone(),
            source.attribution().downstream_key_id().clone(),
            source.attribution().upstream_key_id().clone(),
            source.attribution().session_id().clone(),
        )
        .with_provider(source.attribution().provider()),
        source.protocol(),
        source.model().map(str::to_owned),
        source.input_tokens(),
        source.output_tokens(),
        source.reasoning_tokens(),
        source.cache_read_tokens(),
        source.cache_write_tokens(),
        source.cost(),
        source.billing_source().map(str::to_owned),
        source.allowance(),
        source.status(),
        source.first_byte_ms(),
        source.total_ms(),
    )
}
