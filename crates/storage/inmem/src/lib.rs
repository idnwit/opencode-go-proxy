#![doc = include_str!("../README.md")]

mod accounts;
mod alias;
mod keypool;
mod ops;
mod quota;
mod rebuild;
mod state;
mod timeseries;
mod usage;

use std::sync::Arc;

use parking_lot::{RwLock, RwLockReadGuard, RwLockWriteGuard};

use ocp_storage_contract::StorageError;
use state::State;

/// In-memory storage adapter implementing all four persistence ports.
///
/// Interior mutability uses one scope-local `parking_lot::RwLock` per
/// `.rules/architecture.md` §Ownership: every port method is trivially
/// non-blocking, so each guard acquires and releases inside a single
/// synchronous function and never crosses an await point or I/O.
///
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
        Ok(self.state.read())
    }

    pub(crate) fn write(&self) -> Result<RwLockWriteGuard<'_, State>, StorageError> {
        Ok(self.state.write())
    }
}

impl Default for InMemoryStorage {
    fn default() -> Self {
        Self::new()
    }
}
