#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod client;
mod error;
mod report;
mod validate;

pub use client::{InternalClient, OFFPATH_DEADLINE_SECS, VALIDATE_DEADLINE_SECS};
pub use error::ClientError;
pub use report::{
    REPORT_MAX_ATTEMPTS, REPORT_RETRY_BACKOFF_MS, UsageRollupAccumulator, remote_usage_sink,
    remote_usage_sink_with_rollup, spawn_usage_rollup_loop, to_wire,
};
pub use validate::RemoteValidate;
