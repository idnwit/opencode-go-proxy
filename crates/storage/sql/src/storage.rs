use ocp_storage_contract::StorageError;
use toasty::{Db, Transaction};
use toasty_core::driver::operation::{IsolationLevel, TransactionMode};

use crate::error::map_error;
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

/// Begins a write transaction on `db`.
///
/// SQLite uses `BEGIN IMMEDIATE` so concurrent writers serialize on the
/// reserved lock up front; deferred transactions let two writers hold shared
/// read locks and then deadlock into `SQLITE_BUSY` on upgrade. Remote
/// backends reject `Immediate` and run at `READ COMMITTED`: PostgreSQL's
/// default, but not MySQL's, whose `REPEATABLE READ` would keep serving a
/// stale snapshot after a row lock is granted. That level alone does not
/// protect a read-modify-write, so absolute writes derived from a read need
/// [`crate::row_lock::lock_row`] or a compare-and-swap predicate.
pub(crate) async fn begin_tx<'a>(
    db: &'a mut Db,
    dialect: DatabaseDialect,
) -> Result<Transaction<'a>, StorageError> {
    if dialect == DatabaseDialect::Sqlite {
        db.transaction_builder()
            .mode(TransactionMode::Immediate)
            .begin()
            .await
            .map_err(map_error)
    } else {
        db.transaction_builder()
            .isolation(IsolationLevel::ReadCommitted)
            .begin()
            .await
            .map_err(map_error)
    }
}
