#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod client;
mod error;
mod report;
mod rollup_flush;
mod validate;

pub use client::InternalClient;
pub use error::ClientError;
pub use report::{
    REPORT_MAX_ATTEMPTS, UsageRollupAccumulator, remote_usage_sink, remote_usage_sink_with_rollup,
    to_wire,
};
pub use rollup_flush::UsageRollupFlusher;
pub use validate::RemoteValidate;
