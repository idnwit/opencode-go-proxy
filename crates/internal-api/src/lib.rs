#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod alias;
mod error;
mod ops;
mod report;
mod sync;
mod token;
mod validate;

pub use alias::{AliasTargetWire, AliasWire};
pub use error::WireError;
pub use ops::{
    ErrorClassWire, ErrorCountWire, FailoverCountWire, FailoverReasonWire, KeyOpsWire,
    ModelCountWire, OpsHistogramWire, OpsReportWire, ServedCountWire, ServedStatusWire,
};
pub use report::{
    ProtocolWire, UsageRecordWire, UsageReportRequest, UsageReportResponse, UsageRollupEntryWire,
    UsageRollupRequest, UsageRollupResponse, UsageStatusWire,
};
pub use sync::{
    AuthoritativeKeyWire, AvailabilityWire, DisableCauseWire, FailureClassWire, KeyMaterial,
    MeterSnapshotWire, MeterStatusWire, MetersWire, PoolSyncRequest, PoolSyncResponse,
    PriceRateWire, PricedModelWire, RuntimeKeyStatusWire,
};
pub use token::{ServiceToken, ServiceTokenError};
pub use validate::{KeyHash, QuotaVerdict, ValidateRequest, ValidateResponse};
