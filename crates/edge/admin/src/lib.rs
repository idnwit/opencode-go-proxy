#![doc = include_str!("../README.md")]

use ocp_edge_api::{AdminHandler, AdminRequest, AdminResponse, ProxyError};
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};

/// Machine admin service wired with storage ports.
pub struct AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    storage: S,
}

impl<S> AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    /// Creates the admin service from storage selected by the composition root.
    pub fn new(storage: S) -> Self {
        Self { storage }
    }

    /// Returns the storage port implementation.
    pub fn storage(&self) -> &S {
        &self.storage
    }
}

impl<S> AdminHandler for AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    async fn handle(&self, request: AdminRequest) -> Result<AdminResponse, ProxyError> {
        let _ = request;
        todo!()
    }
}
