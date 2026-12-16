#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod client;
mod console;
mod console_admin;
mod console_parse;
mod console_parse_pool;
mod error;
mod report;
mod validate;

pub use client::{InternalClient, OFFPATH_DEADLINE_SECS, VALIDATE_DEADLINE_SECS};
pub use console::{ConsoleClient, MEMBER_HEADER};
pub use error::ClientError;
pub use report::{REPORT_MAX_ATTEMPTS, REPORT_RETRY_BACKOFF_MS, remote_usage_sink, to_wire};
pub use validate::RemoteValidate;
