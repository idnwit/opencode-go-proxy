#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod aliases;
mod attempt;
mod authenticate;
mod exchange;
mod failover;
mod material;
mod meters;
mod ops;
mod router;
mod service;
mod shadow;
mod sync;
mod upstream_req;
mod usage;
mod validate;

pub use aliases::SharedAliases;

pub use exchange::ForwardExchange;
pub use material::{KeyMaterialPort, MaterialMode, SharedKeyMaterial, StorageKeyMaterial};
pub use ops::{ErrorClass, FailoverReason, KeyOpsSnapshot, OpsCounters, OpsSnapshot};
pub use router::ProviderRouter;
pub use service::{ClockFn, Forwarder, IdGenFn};
pub use sync::{ReconcileOp, reconcile_ops, runtime_report};
pub use usage::{TracePayload, UsageSink, spawn_usage_sink};
pub use validate::{LocalValidate, ValidateMode, ValidatePort, Validated};

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// Maximum bytes held by the non-streaming metering shadow buffer. Larger
/// non-streaming bodies still forward byte-identical; only metering extraction
/// is skipped. docs/specs/core/04-metering.md: parse failure never breaks the
/// stream.
pub(crate) const NONSTREAM_SHADOW_CAP: usize = 1024 * 1024;
