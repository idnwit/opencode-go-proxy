use ocp_pipeline_core::UsageObservation;

use crate::{
    Attribution, MeteringError, RequestTiming, UsageRecord, UsageRecordId, UsageStatus,
    normalize_cost,
};

/// Builds exactly one append-only record from one terminal usage observation.
///
/// The requested model id is required for every protocol because it is taken
/// from the request body. Token, cost, and billing extension fields stay absent
/// when the upstream payload did not carry them, so incomplete and failed
/// exchanges still record whatever was observed.
pub fn record_from_observation(
    id: UsageRecordId,
    observation: &UsageObservation,
    attribution: Attribution,
    timing: RequestTiming,
    status: UsageStatus,
) -> Result<UsageRecord, MeteringError> {
    let model = observation
        .model()
        .map(str::to_owned)
        .ok_or(MeteringError::MissingField)?;
    // A malformed or overflowing cost lexeme degrades to cost-absent rather
    // than discarding the record: the schema records whatever was observed,
    // and token fields must survive a bad cost number.
    let cost = observation
        .cost()
        .and_then(|observed| normalize_cost(observed).ok());
    Ok(UsageRecord {
        id,
        timestamp_unix_ms: timing.started_at_unix_ms(),
        attribution,
        protocol: observation.protocol(),
        model: Some(model),
        input_tokens: observation.input_tokens(),
        output_tokens: observation.output_tokens(),
        reasoning_tokens: observation.reasoning_tokens(),
        cache_read_tokens: observation.cache_read_tokens(),
        cache_write_tokens: observation.cache_write_tokens(),
        cost,
        billing_source: observation.billing_source().map(str::to_owned),
        allowance: observation
            .allowance()
            .and_then(|observed| normalize_cost(observed).ok())
            .map(|micro| micro.value()),
        status,
        first_byte_ms: timing.first_byte_ms(),
        total_ms: timing.total_ms(),
    })
}
