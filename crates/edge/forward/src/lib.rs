#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod attempt;
mod authenticate;
mod exchange;
mod failover;
mod material;
mod meters;
mod service;
mod shadow;
mod sync;
mod upstream_req;
mod usage;
mod validate;

pub use exchange::ForwardExchange;
pub use material::{KeyMaterialPort, MaterialMode, SharedKeyMaterial, StorageKeyMaterial};
pub use service::{ClockFn, Forwarder, IdGenFn};
pub use sync::{ReconcileOp, reconcile_ops, runtime_report};
pub use usage::{UsageSink, spawn_usage_sink};
pub use validate::{LocalValidate, ValidateMode, ValidatePort, Validated};

/// Maximum bytes held by the non-streaming metering shadow buffer. Larger
/// non-streaming bodies still forward byte-identical; only metering extraction
/// is skipped. docs/specs/core/04-metering.md: parse failure never breaks the
/// stream.
pub(crate) const NONSTREAM_SHADOW_CAP: usize = 1024 * 1024;

/// Upper bound of member usage records scanned for month-to-date quota
/// enforcement. v1 computes totals at query time per
/// docs/specs/core/04-metering.md aggregation rule 2; a member beyond this
/// many records in one month is a `TBD:` documented limitation.
pub(crate) const QUOTA_SCAN_LIMIT: usize = 10_000;
