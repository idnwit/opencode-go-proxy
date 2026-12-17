use std::path::Path;

use ocp_storage_contract::StorageError;
use toasty::Db;

use crate::setup;

/// Durable SQLite storage adapter implementing all four persistence ports.
#[derive(Clone)]
pub struct SqliteStorage {
    pub(crate) db: Db,
}

impl SqliteStorage {
    /// Opens or creates a file-backed SQLite database at `path`.
    pub async fn open(path: impl AsRef<Path>) -> Result<Self, StorageError> {
        setup::open_file(path.as_ref()).await
    }

    /// Creates an empty in-memory SQLite database for tests and local wiring.
    pub async fn in_memory() -> Result<Self, StorageError> {
        setup::open_memory().await
    }

    pub(crate) fn db(&self) -> Db {
        self.db.clone()
    }
}
