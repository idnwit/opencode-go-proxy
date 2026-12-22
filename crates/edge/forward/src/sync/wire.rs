//! Pure mapping from runtime state to pool-sync wire types.

use ocp_internal_api::{
    ErrorClassWire, ErrorCountWire, FailoverCountWire, FailoverReasonWire, FailureClassWire,
    KeyOpsWire, MeterSnapshotWire, MeterStatusWire, MetersWire, ModelCountWire, OpsHistogramWire,
    OpsReportWire, PoolSyncRequest, RuntimeKeyStatusWire, ServedCountWire, ServedStatusWire,
};
use ocp_kernel_keypool::{DisableReason, KeyStatus, MeterSnapshot, MeterStatus};

/// Converts live runtime statuses into the sync-request wire report.
pub fn runtime_report(statuses: &[KeyStatus]) -> PoolSyncRequest {
    let keys = statuses
        .iter()
        .map(|status| {
            let last_failure = match status.disabled_reason() {
                Some(DisableReason::InvalidCredential) => Some(FailureClassWire::InvalidCredential),
                _ => None,
            };
            RuntimeKeyStatusWire::new(
                status.key_id().as_str().to_owned(),
                status.sticky_sessions() as u64,
                meters_wire(status),
            )
            .with_cooldown_until(status.cooldown_until_unix())
            .with_last_failure(last_failure)
            .with_invalid_credential_observed_at(status.invalid_credential_observed_at_unix())
        })
        .collect();
    PoolSyncRequest::new(keys)
}

/// Converts kernel meter snapshots to wire form; a snapshot the wire cannot
/// represent (percent above 100) degrades to absent, because one meter never
/// justifies dropping the whole sync round.
fn meters_wire(status: &KeyStatus) -> MetersWire {
    fn convert(snapshot: Option<&MeterSnapshot>) -> Option<MeterSnapshotWire> {
        let snapshot = snapshot?;
        let status = match snapshot.status() {
            MeterStatus::Ok => MeterStatusWire::Ok,
            MeterStatus::RateLimited => MeterStatusWire::RateLimited,
        };
        match MeterSnapshotWire::new(
            status,
            snapshot.percent(),
            snapshot.resets_at_unix(),
            snapshot.observed_at_unix(),
        ) {
            Ok(wire) => Some(wire),
            Err(error) => {
                tracing::warn!(
                    code = error.code(),
                    "meter snapshot dropped from sync report"
                );
                None
            }
        }
    }
    let meters = status.meters();
    MetersWire::new(
        convert(meters.rolling()),
        convert(meters.weekly()),
        convert(meters.monthly()),
    )
    .with_availability(meters.availability().map(|snapshot| {
        ocp_internal_api::AvailabilityWire {
            available: snapshot.available,
            observed_at_unix: snapshot.observed_at_unix,
            balances: snapshot.balances.clone(),
        }
    }))
}

/// Converts the forwarder ops snapshot into the sync-report wire payload of
/// docs/specs/core/06-account-service.md sync rule 3.
pub fn ops_report_wire(snapshot: &crate::ops::OpsSnapshot) -> OpsReportWire {
    fn error_class(class: crate::ops::ErrorClass) -> ErrorClassWire {
        match class {
            crate::ops::ErrorClass::RateLimited => ErrorClassWire::RateLimited,
            crate::ops::ErrorClass::Upstream5xx => ErrorClassWire::Upstream5xx,
            crate::ops::ErrorClass::Upstream4xx => ErrorClassWire::Upstream4xx,
            crate::ops::ErrorClass::Network => ErrorClassWire::Network,
            crate::ops::ErrorClass::InvalidCredential => ErrorClassWire::InvalidCredential,
            crate::ops::ErrorClass::ClientAbort => ErrorClassWire::ClientAbort,
        }
    }
    fn failover_reason(reason: crate::ops::FailoverReason) -> FailoverReasonWire {
        match reason {
            crate::ops::FailoverReason::RateLimited => FailoverReasonWire::RateLimited,
            crate::ops::FailoverReason::Upstream5xx => FailoverReasonWire::Upstream5xx,
            crate::ops::FailoverReason::Network => FailoverReasonWire::Network,
            crate::ops::FailoverReason::InvalidCredential => FailoverReasonWire::InvalidCredential,
        }
    }
    fn served_status(status: &str) -> ServedStatusWire {
        match status {
            "incomplete" => ServedStatusWire::Incomplete,
            "failed" => ServedStatusWire::Failed,
            _ => ServedStatusWire::Completed,
        }
    }
    fn histograms(
        entries: &[(String, [u64; crate::ops::HISTOGRAM_SLOTS])],
    ) -> Vec<OpsHistogramWire> {
        entries
            .iter()
            .map(|(model, counts)| OpsHistogramWire::new(model.clone(), counts.to_vec()))
            .collect()
    }
    let keys = snapshot
        .keys
        .iter()
        .map(|(key, ops)| {
            KeyOpsWire::new(
                key.clone(),
                ops.served
                    .iter()
                    .map(|(model, status, count)| {
                        ServedCountWire::new(model.clone(), served_status(status), *count)
                    })
                    .collect(),
                ops.errors
                    .iter()
                    .map(|(class, count)| ErrorCountWire::new(error_class(*class), *count))
                    .collect(),
                ops.errors_5xx_by_model
                    .iter()
                    .map(|(model, count)| ModelCountWire::new(model.clone(), *count))
                    .collect(),
                ops.failovers
                    .iter()
                    .map(|(reason, count)| FailoverCountWire::new(failover_reason(*reason), *count))
                    .collect(),
                histograms(&ops.ttft_ms),
                histograms(&ops.generation_ms),
            )
        })
        .collect();
    OpsReportWire::new(snapshot.boot_id.clone(), snapshot.bounds_ms.to_vec(), keys)
}

/// Conversion from the provider-neutral contract view to the wire shape;
/// lives here because internal-api deliberately knows nothing of the
/// upstream contract.
fn rate_wire(rate: &ocp_upstream_contract::PriceRate) -> ocp_internal_api::PriceRateWire {
    ocp_internal_api::PriceRateWire {
        peak: rate.peak().to_owned(),
        offpeak: rate.offpeak().map(str::to_owned),
    }
}

/// Converts one contract catalog entry to wire form.
pub fn priced_model_wire(
    model: &ocp_upstream_contract::PricedModel,
) -> ocp_internal_api::PricedModelWire {
    let pricing = model.pricing();
    ocp_internal_api::PricedModelWire {
        id: model.id().to_owned(),
        name: model.name().map(str::to_owned),
        input: pricing.and_then(|p| p.input.as_ref()).map(rate_wire),
        cache_read: pricing.and_then(|p| p.cache_read.as_ref()).map(rate_wire),
        output: pricing.and_then(|p| p.output.as_ref()).map(rate_wire),
    }
}
