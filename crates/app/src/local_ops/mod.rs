//! In-process console operations backed by the account core.
//!
//! The combined console-service binary holds the identity adapter locally
//! (Clerk JWT or dev mode are provider concerns) and calls account core use
//! cases directly: there is no HTTP client or trusted member header between
//! the UI and its business state. Every authenticated request provisions or
//! refreshes the member in process and resolves the effective role from the
//! stored member record.

use std::sync::Arc;

use ocp_account::AccountCore;
use ocp_storage_contract::{
    AccountStore, AliasStore, KeyPoolStore, QuotaStore, TimeSeriesStore, UsageStore,
};

mod aliases;
mod identity;
mod operations;
mod pool;
mod teams;
mod tokens;
mod usage;

#[cfg(test)]
mod tests;

/// Console operations over the in-process account core and identity adapter.
pub struct LocalConsole<S, V>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + AliasStore
        + TimeSeriesStore
        + Clone
        + Send
        + Sync
        + 'static,
{
    account: Arc<AccountCore<S>>,
    identity: V,
}

impl<S, V> LocalConsole<S, V>
where
    S: AccountStore
        + UsageStore
        + QuotaStore
        + KeyPoolStore
        + AliasStore
        + TimeSeriesStore
        + Clone
        + Send
        + Sync
        + 'static,
{
    /// Creates the local console operations over the account core.
    pub fn new(account: Arc<AccountCore<S>>, identity: V) -> Self {
        Self { account, identity }
    }
}
