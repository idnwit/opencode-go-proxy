#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod accounts;
mod aggregate;
mod alias;
mod alias_migrate;
mod codec;
mod error;
mod keypool;
mod migrate;
mod models;
mod ops;
mod ops_schema;
mod quota;
mod remote_migrate;
#[cfg(feature = "sqlite")]
mod rollup_recovery;
mod row_lock;
mod schema;
mod setup;
mod storage;
mod timeseries;
mod timeseries_migrate;
mod uri;
mod usage;

pub use storage::SqlStorage;
pub use uri::{DatabaseDialect, parse_dialect, redact_database_url, sqlite_file_path};
