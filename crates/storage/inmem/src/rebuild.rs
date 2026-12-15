//! Copying helpers for kernel types.
//!
//! Kernel invariant types do not implement `Clone`: copies are rebuilt through
//! their validated constructors from getter values. Reconstruction of an
//! already valid value cannot fail; the error paths exist only because the
//! constructors are fallible in general.

use ocp_kernel_accounts::{DownstreamToken, Member, Team};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, record_from_observation,
};
use ocp_kernel_quota::QuotaPolicy;
use ocp_pipeline_core::{ObservedCost, ObservedTokens, UsageObservation};
use ocp_storage_contract::{StorageError, StoredUpstreamKey, UpstreamKeySecret};

/// Copies a member, including its private policy when present.
pub(crate) fn member(source: &Member) -> Result<Member, StorageError> {
    Member::new(
        source.id().clone(),
        source.clerk_subject().to_owned(),
        source.email().to_owned(),
        source.display_name().to_owned(),
        source.role(),
        source.enabled(),
        source.private_policy().map(policy),
    )
    .map_err(|_| StorageError::InvalidInput)
}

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
}

/// Renders integer micro-USD as an exact six-digit decimal lexeme so the
/// metering normalization round-trips losslessly.
fn micro_lexeme(micros: u64) -> String {
    format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

/// Copies one usage record through the metering constructor.
///
/// Every field visible through the record's getters is carried over. The cost
/// round-trips exactly because the micro-USD integer renders as a six-digit
/// decimal and normalization never rounds at that precision.
pub(crate) fn usage_record(source: &UsageRecord) -> Result<UsageRecord, StorageError> {
    let model = source.model().ok_or(StorageError::InvalidInput)?.to_owned();
    let tokens = ObservedTokens::new(
        source.input_tokens(),
        source.output_tokens(),
        source.reasoning_tokens(),
        source.cache_read_tokens(),
        source.cache_write_tokens(),
    );
    let cost = source
        .cost()
        .map(|c| ObservedCost::from_decimal_lexeme(micro_lexeme(c.value())));
    let observation = UsageObservation::new(
        source.protocol(),
        Some(model),
        tokens,
        cost,
        source.billing_source().map(str::to_owned),
        source.allowance(),
    );
    let attribution = Attribution::new(
        source.attribution().user_id().clone(),
        source.attribution().downstream_key_id().clone(),
        source.attribution().upstream_key_id().clone(),
        source.attribution().session_id().clone(),
    );
    let timing = RequestTiming::new(
        source.timestamp_unix_ms(),
        source.first_byte_ms(),
        source.total_ms(),
    );
    record_from_observation(
        UsageRecordId::new(source.id().as_str()),
        &observation,
        attribution,
        timing,
        source.status(),
    )
    .map_err(|_| StorageError::InvalidInput)
}
