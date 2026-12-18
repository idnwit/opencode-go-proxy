#![doc = include_str!("../README.md")]

mod accounts;
mod keypool;
mod quota;
mod rebuild;
mod state;
mod timeseries;
mod usage;

use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use ocp_storage_contract::StorageError;
use state::State;

/// In-memory storage adapter implementing all four persistence ports.
///
/// Interior mutability uses one `std::sync::RwLock`: every port method is
/// trivially non-blocking, so no lock is ever held across an await point.
/// The lock is an explicit, approved exception to the workspace no-locks
/// rule for this bootstrap adapter; the first durable adapter must use an
/// owner-task design instead.
///
/// A poisoned lock means a writer panicked mid-update, so the state is no
/// longer trustworthy: every subsequent access fails with
/// [`StorageError::Unavailable`] rather than risking inconsistent reads.
/// Cloning shares the one underlying store: composition roots wire several
/// feature services over the same adapter, so clones are handles to one
/// owner, never copies of state.
#[derive(Clone)]
pub struct InMemoryStorage {
    state: Arc<RwLock<State>>,
}

impl InMemoryStorage {
    /// Creates an empty in-memory storage adapter.
    pub fn new() -> Self {
        Self {
            state: Arc::new(RwLock::new(State::new())),
        }
    }

    pub(crate) fn read(&self) -> Result<RwLockReadGuard<'_, State>, StorageError> {
        self.state.read().map_err(|_| StorageError::Unavailable)
    }

    pub(crate) fn write(&self) -> Result<RwLockWriteGuard<'_, State>, StorageError> {
        self.state.write().map_err(|_| StorageError::Unavailable)
    }
}

impl Default for InMemoryStorage {
    fn default() -> Self {
        Self::new()
    }
}
