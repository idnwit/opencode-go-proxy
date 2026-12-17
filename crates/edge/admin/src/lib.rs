#![doc = include_str!("../README.md")]

mod date;
mod directory;
mod error;
mod generate;
mod inspect;
mod json;
mod service;
mod views;
mod wire;
mod wire_directory;
mod wire_ops;

pub use error::AdminError;
pub use inspect::{NullPoolInspector, PoolInspector};
pub use service::{AdminService, ClockSource, MAX_ACTIVE_TOKENS_PER_MEMBER, RandomnessSource};
pub use views::{DownstreamKeyView, TokenCreation, UpstreamKeyView};
pub use wire::error_response;

use ocp_edge_api::{AdminHandler, AdminRequest, AdminResponse, ProxyError};
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};

impl<S> AdminHandler for AdminService<S>
where
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore + Send + Sync,
{
    /// Handles one authenticated machine admin request.
    ///
    /// Domain failures map to the upstream-shaped error envelope with the
    /// status of their stable error code; routing never panics on any path or
    /// body bytes.
    async fn handle(&self, request: AdminRequest) -> Result<AdminResponse, ProxyError> {
        match wire::route(self, &request).await {
            Ok(response) => Ok(response),
            Err(error) => Ok(error_response(&error)),
        }
    }
}

#[cfg(test)]
mod pool_admin_tests;
#[cfg(test)]
mod quota_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod testsupport;
#[cfg(test)]
mod wire_method_tests;
#[cfg(test)]
mod wire_team_tests;
#[cfg(test)]
mod wire_tests;
