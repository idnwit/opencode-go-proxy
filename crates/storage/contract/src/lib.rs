#![doc = include_str!("../README.md")]

mod account;
mod alias;
mod error;
mod keypool;
mod ops;
mod quota;
mod timeseries;
mod usage;
mod usage_aggregate;
mod usage_fold;
mod usage_rollup;

pub use alias::{
    AliasAuditEntry, AliasChange, AliasDefinition, AliasStore, AliasTarget, MAX_ALIAS_TARGETS,
    StoredAlias,
};
pub use keypool::{KeyPoolStore, StoredUpstreamKey, UpstreamKeySecret};
pub use ops::{OpsCheckpoint, OpsCheckpointStore};
pub use timeseries::TimeSeriesStore;

pub use account::AccountStore;
pub use error::StorageError;
pub use quota::QuotaStore;
pub use usage::{UsageGroup, UsageQuery, UsageStore};
pub use usage_aggregate::UsageAggregate;
pub use usage_fold::{RollupKeyRef, UsageFold, protocol_key};
pub use usage_rollup::UsageRollupDelta;

/// Default upstream provider id used when a record or delta omits one.
pub const DEFAULT_PROVIDER: &str = "opencode-go";
