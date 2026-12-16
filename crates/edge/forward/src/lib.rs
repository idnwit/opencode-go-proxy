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
pub use usage::UsageSink;
pub use validate::{LocalValidate, ValidateMode, ValidatePort, Validated};

/// Builds the standard [`UsageSink`] in concrete composition code.
///
/// The macro expands at the call site so the storage type is concrete there:
/// the spawned append future is then provably `Send`, which generic library
/// code cannot prove for `async fn` trait methods. Composition roots call it
/// once with their `Arc` storage handle:
///
/// ```ignore
/// let sink = ocp_edge_forward::spawn_usage_sink!(storage);
/// ```
#[macro_export]
macro_rules! spawn_usage_sink {
    ($storage:expr) => {{
        let storage = ::std::sync::Arc::clone(&$storage);
        ::std::sync::Arc::new(move |record| {
            let storage = ::std::sync::Arc::clone(&storage);
            if let Ok(handle) = ::tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let result =
                        ocp_storage_contract::UsageStore::append_usage(&*storage, record).await;
                    if let Err(error) = result {
                        ::tracing::warn!(
                            code = error.code(),
                            "usage record append failed; dropping record"
                        );
                    }
                });
            } else {
                ::tracing::warn!("usage record dropped: no tokio runtime at finalization");
            }
        }) as $crate::UsageSink
    }};
}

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
