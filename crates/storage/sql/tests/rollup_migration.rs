//! Crash safety of the `usage_rollups` rebuild, on real SQLite files.
#![cfg(feature = "sqlite")]

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ocp_storage_contract::{StorageError, UsageGroup, UsageQuery, UsageStore};
use ocp_storage_sql::SqlStorage;
use toasty::stmt::Value;
use toasty_driver_sqlite::Sqlite;

const KEY_COLS: &str = "utc_day TEXT NOT NULL, user_id TEXT NOT NULL, \
    downstream_key_id TEXT NOT NULL, model TEXT NOT NULL, protocol TEXT NOT NULL";
const METRICS: [&str; 16] = [
    "requests",
    "incomplete_requests",
    "failed_requests",
    "input_tokens",
    "output_tokens",
    "reasoning_tokens",
    "cache_read_tokens",
    "cache_write_tokens",
    "cost_micro_usd",
    "allowance",
    "first_byte_ms_sum",
    "first_byte_count",
    "total_ms_sum",
    "gen_ms_sum",
    "gen_output_tokens",
    "cost_known_requests",
];

struct TempDb {
    path: PathBuf,
}

impl TempDb {
    /// Creates a database at the current schema, then drops its rollup table.
    async fn without_rollups(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let temp = Self {
            path: std::env::temp_dir().join(format!(
                "ocp-rollup-migration-{}-{label}-{nanos}.sqlite",
                std::process::id()
            )),
        };
        temp.open().await.expect("fresh schema");
        temp.raw("DROP TABLE usage_rollups").await;
        temp
    }

    fn path(&self) -> &Path {
        &self.path
    }

    async fn open(&self) -> Result<SqlStorage, StorageError> {
        SqlStorage::open(&format!("sqlite:{}", self.path().display())).await
    }

    async fn raw(&self, sql: &str) -> Vec<Value> {
        let mut db = toasty::Db::builder()
            .max_pool_size(1)
            .build(Sqlite::open(self.path()))
            .await
            .expect("raw open");
        toasty::sql::query(sql)
            .exec(&mut db)
            .await
            .expect("raw sql")
    }

    async fn count(&self, sql: &str) -> i64 {
        match self.raw(sql).await.first().and_then(Value::as_record) {
            Some(record) => match record.as_slice().first() {
                Some(Value::I64(count)) => *count,
                other => panic!("unexpected count value: {other:?}"),
            },
            None => panic!("count query returned no row"),
        }
    }

    /// Creates the pre-provider table shape, optionally holding alice's row.
    async fn legacy(&self, requests: Option<u64>) {
        self.raw(&format!(
            "CREATE TABLE usage_rollups ({KEY_COLS}, requests INTEGER, \
             PRIMARY KEY (utc_day, user_id, downstream_key_id, model, protocol))"
        ))
        .await;
        if let Some(requests) = requests {
            self.raw(&format!(
                "INSERT INTO usage_rollups VALUES \
                 ('1970-01-01', 'alice', 'dk-1', 'm', 'messages', {requests})"
            ))
            .await;
        }
    }

    /// Creates `table` in the current shape, optionally holding alice's row.
    async fn current(&self, table: &str, requests: Option<u64>) {
        let metrics: Vec<String> = METRICS
            .iter()
            .map(|col| format!("{col} INTEGER NOT NULL"))
            .collect();
        self.raw(&format!(
            "CREATE TABLE {table} ({KEY_COLS}, provider TEXT NOT NULL, {}, \
             PRIMARY KEY (utc_day, user_id, downstream_key_id, provider, model, protocol))",
            metrics.join(", ")
        ))
        .await;
        if let Some(requests) = requests {
            self.raw(&format!(
                "INSERT INTO {table} VALUES ('1970-01-01', 'alice', 'dk-1', 'm', 'messages', \
                 'opencode-go', {requests}{})",
                ", 0".repeat(METRICS.len() - 1)
            ))
            .await;
        }
    }

    async fn staging_tables(&self) -> i64 {
        self.count("SELECT COUNT(*) FROM sqlite_master WHERE name = 'usage_rollups_new'")
            .await
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        // Best-effort test cleanup; a failed removal only leaves temp files.
        let _ = std::fs::remove_file(&self.path);
        for suffix in ["-wal", "-shm", "-journal"] {
            let mut sidecar = self.path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let _ = std::fs::remove_file(PathBuf::from(sidecar));
        }
    }
}

async fn total_requests(storage: &SqlStorage) -> u64 {
    let query = UsageQuery::new(None, 0, 86_400_000, UsageGroup::ModelProvider).expect("query");
    let rows = storage.query_usage(&query).await.expect("query rollups");
    rows.iter().map(|row| row.requests()).sum()
}

async fn assert_recovers(temp: &TempDb, want_requests: u64, case: &str) {
    let storage = temp
        .open()
        .await
        .unwrap_or_else(|error| panic!("case={case}: boot failed: {error:?}"));
    assert_eq!(total_requests(&storage).await, want_requests, "case={case}");
    drop(storage);
    assert_eq!(temp.staging_tables().await, 0, "case={case}");
    temp.open()
        .await
        .unwrap_or_else(|error| panic!("case={case}: reopen failed: {error:?}"));
}

#[tokio::test]
async fn boot_recovers_when_crash_left_a_stale_copy_beside_the_original() {
    for (case, copied) in [("before-insert", None), ("after-insert", Some(5))] {
        let temp = TempDb::without_rollups(case).await;
        temp.legacy(Some(5)).await;
        temp.current("usage_rollups_new", copied).await;
        assert_recovers(&temp, 5, case).await;
    }
}

#[tokio::test]
async fn boot_finishes_the_rename_when_crash_dropped_the_original() {
    let temp = TempDb::without_rollups("original-missing").await;
    temp.current("usage_rollups_new", Some(5)).await;
    assert_recovers(&temp, 5, "original-missing").await;

    // An earlier release already created an empty table over the gap.
    let temp = TempDb::without_rollups("original-empty").await;
    temp.current("usage_rollups", None).await;
    temp.current("usage_rollups_new", Some(5)).await;
    assert_recovers(&temp, 5, "original-empty").await;
}

#[tokio::test]
async fn boot_fails_closed_when_both_copies_hold_different_rows() {
    let temp = TempDb::without_rollups("ambiguous").await;
    temp.current("usage_rollups", Some(7)).await;
    temp.current("usage_rollups_new", Some(5)).await;
    assert_eq!(
        temp.open().await.err(),
        Some(StorageError::Unavailable),
        "case=ambiguous"
    );
    for (table, want) in [("usage_rollups", 7), ("usage_rollups_new", 5)] {
        assert_eq!(
            temp.count(&format!("SELECT requests FROM {table}")).await,
            want,
            "case={table}"
        );
    }
}

#[tokio::test]
async fn failed_rebuild_rolls_back_to_the_untouched_original() {
    let temp = TempDb::without_rollups("rollback").await;
    temp.legacy(Some(5)).await;
    // A NULL counter violates the rebuilt table's constraint mid-rebuild.
    temp.raw(
        "INSERT INTO usage_rollups VALUES ('1970-01-01', 'bob', 'dk-2', 'm', 'messages', NULL)",
    )
    .await;
    assert_eq!(temp.open().await.err(), Some(StorageError::Unavailable));
    assert_eq!(temp.staging_tables().await, 0, "case=no-staging-leftover");
    assert_eq!(
        temp.count("SELECT COUNT(*) FROM usage_rollups").await,
        2,
        "case=original-kept"
    );
}
