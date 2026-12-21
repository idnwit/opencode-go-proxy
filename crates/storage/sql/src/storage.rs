use ocp_storage_contract::StorageError;
use toasty::Db;

use crate::setup;
use crate::uri::DatabaseDialect;

/// Durable SQL storage adapter implementing every persistence port across
/// SQLite, PostgreSQL, and MySQL via Toasty.
#[derive(Clone)]
pub struct SqlStorage {
    pub(crate) db: Db,
    pub(crate) dialect: DatabaseDialect,
}

impl SqlStorage {
    /// Opens or creates a SQL database selected by URI scheme
    /// (`sqlite:`, `postgres://`, `postgresql://`, or `mysql://`).
    pub async fn open(uri: &str) -> Result<Self, StorageError> {
        setup::open_uri(uri).await
    }

    /// Creates an empty in-memory SQLite database for tests and local wiring.
    #[cfg(feature = "sqlite")]
    pub async fn in_memory() -> Result<Self, StorageError> {
        setup::open_memory().await
    }

    pub(crate) fn db(&self) -> Db {
        self.db.clone()
    }

    /// Returns the selected backend dialect for dialect-specific statements.
    pub(crate) fn dialect(&self) -> DatabaseDialect {
        self.dialect
    }
}
