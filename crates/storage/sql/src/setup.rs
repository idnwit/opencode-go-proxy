#[cfg(feature = "sqlite")]
use std::path::Path;

#[cfg(feature = "sqlite")]
use tokio::io::AsyncReadExt;

use ocp_storage_contract::StorageError;
#[cfg(feature = "sqlite")]
use toasty::Db;
#[cfg(feature = "sqlite")]
use toasty_driver_sqlite::Sqlite;

use crate::{
    SqlStorage,
    error::map_error,
    models::{
        MemberRow, MembershipRow, PrivatePolicyRow, TeamRow, TokenRow, TsBatchRow, TsSampleRow,
        TsSeriesRow, UpstreamKeyRow, UsageRollupBatchRow, UsageRollupRow, UsageRow,
    },
    schema::{self, SchemaState},
    uri::{self, DatabaseDialect, DatabaseTarget},
};

fn model_builder() -> toasty::db::Builder {
    let mut builder = toasty::Db::builder();
    builder.models(toasty::models!(
        MemberRow,
        TokenRow,
        PrivatePolicyRow,
        TeamRow,
        MembershipRow,
        UsageRow,
        UpstreamKeyRow,
        UsageRollupRow,
        UsageRollupBatchRow,
        TsSeriesRow,
        TsSampleRow,
        TsBatchRow
    ));
    builder
}

#[cfg(feature = "sqlite")]
async fn build_sqlite(driver: Sqlite) -> Result<Db, StorageError> {
    model_builder()
        .max_pool_size(1)
        .build(driver)
        .await
        .map_err(map_error)
}

pub(crate) async fn open_uri(uri: &str) -> Result<SqlStorage, StorageError> {
    match uri::parse_target(uri)? {
        DatabaseTarget::SqliteMemory => {
            #[cfg(feature = "sqlite")]
            {
                open_memory().await
            }
            #[cfg(not(feature = "sqlite"))]
            {
                Err(StorageError::Unavailable)
            }
        }
        DatabaseTarget::SqliteFile(path) => {
            #[cfg(feature = "sqlite")]
            {
                open_sqlite_file(&path).await
            }
            #[cfg(not(feature = "sqlite"))]
            {
                let _ = path;
                Err(StorageError::Unavailable)
            }
        }
        DatabaseTarget::Postgres(url) => {
            #[cfg(feature = "postgresql")]
            {
                open_remote(&url, DatabaseDialect::Postgres).await
            }
            #[cfg(not(feature = "postgresql"))]
            {
                let _ = url;
                Err(StorageError::Unavailable)
            }
        }
        DatabaseTarget::Mysql(url) => {
            #[cfg(feature = "mysql")]
            {
                open_remote(&url, DatabaseDialect::Mysql).await
            }
            #[cfg(not(feature = "mysql"))]
            {
                let _ = url;
                Err(StorageError::Unavailable)
            }
        }
    }
}

#[cfg(feature = "sqlite")]
pub(crate) async fn open_memory() -> Result<SqlStorage, StorageError> {
    let db = build_sqlite(Sqlite::in_memory()).await?;
    db.push_schema().await.map_err(map_error)?;
    Ok(SqlStorage { db })
}

#[cfg(feature = "sqlite")]
pub(crate) async fn open_sqlite_file(path: &Path) -> Result<SqlStorage, StorageError> {
    if check_existing_file(path).await? {
        create_private_file(path).await?;
    }
    let mut db = build_sqlite(Sqlite::open(path)).await?;
    migrate_existing_schema(&mut db).await?;
    match schema::preflight(&mut db, DatabaseDialect::Sqlite).await? {
        SchemaState::Ready => Ok(SqlStorage { db }),
        SchemaState::Fresh => {
            db.push_schema().await.map_err(map_error)?;
            Ok(SqlStorage { db })
        }
    }
}

#[cfg(any(feature = "postgresql", feature = "mysql"))]
async fn open_remote(url: &str, dialect: DatabaseDialect) -> Result<SqlStorage, StorageError> {
    let mut db = model_builder().connect(url).await.map_err(map_error)?;
    match schema::preflight(&mut db, dialect).await? {
        SchemaState::Ready => Ok(SqlStorage { db }),
        SchemaState::Fresh => {
            db.push_schema().await.map_err(map_error)?;
            Ok(SqlStorage { db })
        }
    }
}

#[cfg(feature = "sqlite")]
async fn migrate_existing_schema(db: &mut Db) -> Result<(), StorageError> {
    ensure_bool_column(db, "upstream_keys", "free_models_enabled", true).await?;
    ensure_bool_column(db, "upstream_keys", "trace_enabled", false).await?;
    ensure_bool_column(db, "members", "trace_enabled", false).await?;
    ensure_bool_column(db, "tokens", "trace_enabled", false).await?;
    ensure_rollup_tables(db).await?;
    ensure_timeseries_tables(db).await?;
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn ensure_bool_column(
    db: &mut Db,
    table: &str,
    column: &str,
    default_value: bool,
) -> Result<(), StorageError> {
    let rows = toasty::sql::query(format!("PRAGMA table_info(\"{table}\")"))
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    let has_column = rows.iter().any(|row| {
        row.as_record()
            .and_then(|record| record.as_slice().get(1))
            .and_then(toasty::stmt::Value::as_str)
            == Some(column)
    });
    if !has_column {
        let default_int = if default_value { 1 } else { 0 };
        toasty::sql::query(format!(
            "ALTER TABLE \"{table}\" ADD COLUMN \"{column}\" BOOLEAN NOT NULL DEFAULT {default_int}"
        ))
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    }
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn ensure_rollup_tables(db: &mut Db) -> Result<(), StorageError> {
    let rows = toasty::sql::query("PRAGMA table_info(\"usage_records\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS usage_rollups (
            utc_day TEXT NOT NULL,
            user_id TEXT NOT NULL,
            downstream_key_id TEXT NOT NULL,
            provider TEXT NOT NULL,
            model TEXT NOT NULL,
            protocol TEXT NOT NULL,
            requests INTEGER NOT NULL,
            incomplete_requests INTEGER NOT NULL,
            failed_requests INTEGER NOT NULL,
            input_tokens INTEGER NOT NULL,
            output_tokens INTEGER NOT NULL,
            reasoning_tokens INTEGER NOT NULL,
            cache_read_tokens INTEGER NOT NULL,
            cache_write_tokens INTEGER NOT NULL,
            cost_micro_usd INTEGER NOT NULL,
            allowance INTEGER NOT NULL,
            first_byte_ms_sum INTEGER NOT NULL,
            first_byte_count INTEGER NOT NULL,
            total_ms_sum INTEGER NOT NULL,
            gen_ms_sum INTEGER NOT NULL,
            gen_output_tokens INTEGER NOT NULL,
            cost_known_requests INTEGER NOT NULL,
            PRIMARY KEY (utc_day, user_id, downstream_key_id, provider, model, protocol)
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;

    migrate_usage_rollups_columns(db).await?;

    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_usage_rollups_by_user_id ON usage_rollups (user_id)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS usage_rollup_batches (
            batch_id TEXT PRIMARY KEY NOT NULL,
            delta_count INTEGER NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn ensure_timeseries_tables(db: &mut Db) -> Result<(), StorageError> {
    let rows = toasty::sql::query("PRAGMA table_info(\"usage_records\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if rows.is_empty() {
        return Ok(());
    }
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS ts_series (
            series_id TEXT PRIMARY KEY NOT NULL,
            metric TEXT NOT NULL,
            canonical_key TEXT NOT NULL,
            labels_encoded TEXT NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_ts_series_by_metric ON ts_series (metric)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS ts_samples (
            resolution TEXT NOT NULL,
            bucket_ts INTEGER NOT NULL,
            series_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            count INTEGER NOT NULL,
            counter_value INTEGER NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY (resolution, bucket_ts, series_id)
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_ts_samples_by_series_id ON ts_samples (series_id)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE TABLE IF NOT EXISTS ts_batches (
            batch_id TEXT PRIMARY KEY NOT NULL,
            ingested_at_unix_s INTEGER NOT NULL,
            point_count INTEGER NOT NULL
        )",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    toasty::sql::query(
        "CREATE INDEX IF NOT EXISTS index_ts_batches_by_ingested_at_unix_s ON ts_batches (ingested_at_unix_s)",
    )
    .exec(db)
    .await
    .map_err(|_| StorageError::Unavailable)?;
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn migrate_usage_rollups_columns(db: &mut Db) -> Result<(), StorageError> {
    let info_rows = toasty::sql::query("PRAGMA table_info(\"usage_rollups\")")
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let mut existing_cols = Vec::with_capacity(info_rows.len());
    let mut provider_in_pk = false;
    for row in &info_rows {
        let fields = row
            .as_record()
            .map(|record| record.as_slice())
            .ok_or(StorageError::Unavailable)?;
        let Some(name) = fields.get(1).and_then(toasty::stmt::Value::as_str) else {
            return Err(StorageError::Unavailable);
        };
        let pk_order = match fields.get(5) {
            Some(toasty::stmt::Value::I64(v)) => *v,
            _ => return Err(StorageError::Unavailable),
        };
        if name == "provider" && pk_order > 0 {
            provider_in_pk = true;
        }
        existing_cols.push(name.to_owned());
    }

    const INT_METRIC_COLS: [&str; 16] = [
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

    if !provider_in_pk {
        let has_col = |col: &str| existing_cols.iter().any(|c| c == col);
        let provider_expr = if has_col("provider") {
            "provider"
        } else {
            "'opencode-go'"
        };
        let mut select_exprs = vec![
            "utc_day".to_owned(),
            "user_id".to_owned(),
            "downstream_key_id".to_owned(),
            provider_expr.to_owned(),
            "model".to_owned(),
            "protocol".to_owned(),
        ];
        for col in INT_METRIC_COLS {
            if has_col(col) {
                select_exprs.push(col.to_owned());
            } else {
                select_exprs.push("0".to_owned());
            }
        }
        toasty::sql::query(
            "CREATE TABLE usage_rollups_new (
                utc_day TEXT NOT NULL,
                user_id TEXT NOT NULL,
                downstream_key_id TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT NOT NULL,
                protocol TEXT NOT NULL,
                requests INTEGER NOT NULL,
                incomplete_requests INTEGER NOT NULL,
                failed_requests INTEGER NOT NULL,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                reasoning_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                cache_write_tokens INTEGER NOT NULL,
                cost_micro_usd INTEGER NOT NULL,
                allowance INTEGER NOT NULL,
                first_byte_ms_sum INTEGER NOT NULL,
                first_byte_count INTEGER NOT NULL,
                total_ms_sum INTEGER NOT NULL,
                gen_ms_sum INTEGER NOT NULL,
                gen_output_tokens INTEGER NOT NULL,
                cost_known_requests INTEGER NOT NULL,
                PRIMARY KEY (utc_day, user_id, downstream_key_id, provider, model, protocol)
            )",
        )
        .exec(db)
        .await
        .map_err(|_| StorageError::Unavailable)?;
        let insert_sql = format!(
            "INSERT INTO usage_rollups_new (
                utc_day, user_id, downstream_key_id, provider, model, protocol,
                requests, incomplete_requests, failed_requests, input_tokens, output_tokens,
                reasoning_tokens, cache_read_tokens, cache_write_tokens, cost_micro_usd,
                allowance, first_byte_ms_sum, first_byte_count, total_ms_sum, gen_ms_sum,
                gen_output_tokens, cost_known_requests
            ) SELECT {} FROM usage_rollups",
            select_exprs.join(", ")
        );
        toasty::sql::query(insert_sql)
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
        toasty::sql::query("DROP TABLE usage_rollups")
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
        toasty::sql::query("ALTER TABLE usage_rollups_new RENAME TO usage_rollups")
            .exec(db)
            .await
            .map_err(|_| StorageError::Unavailable)?;
    } else {
        for col in INT_METRIC_COLS {
            if !existing_cols.iter().any(|c| c == col) {
                toasty::sql::query(format!(
                    "ALTER TABLE \"usage_rollups\" ADD COLUMN \"{col}\" INTEGER NOT NULL DEFAULT 0"
                ))
                .exec(db)
                .await
                .map_err(|_| StorageError::Unavailable)?;
            }
        }
    }
    Ok(())
}

/// Checks the existing path or reports that it was absent.
///
/// Returns `true` when `path` is absent so the caller creates a private file
/// with mode 0600 on Unix. Existing files must already deny group and other
/// permission bits, fail closed otherwise, and keep their permissions.
/// Non-files fail closed.
#[cfg(feature = "sqlite")]
async fn check_existing_file(path: &Path) -> Result<bool, StorageError> {
    match tokio::fs::metadata(path).await {
        Ok(metadata) => {
            if !metadata.is_file() {
                return Err(StorageError::Unavailable);
            }
            ensure_private_permissions(&metadata)?;
            if metadata.len() == 0 {
                return Ok(false);
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(true),
        Err(_) => return Err(StorageError::Unavailable),
    }
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    let mut header = [0u8; 16];
    file.read_exact(&mut header)
        .await
        .map_err(|_| StorageError::Unavailable)?;
    if &header != b"SQLite format 3\0" {
        return Err(StorageError::Unavailable);
    }
    Ok(false)
}

#[cfg(all(feature = "sqlite", unix))]
fn ensure_private_permissions(metadata: &std::fs::Metadata) -> Result<(), StorageError> {
    use std::os::unix::fs::PermissionsExt;
    if metadata.permissions().mode() & 0o077 != 0 {
        return Err(StorageError::Unavailable);
    }
    Ok(())
}

#[cfg(all(feature = "sqlite", not(unix)))]
fn ensure_private_permissions(_metadata: &std::fs::Metadata) -> Result<(), StorageError> {
    Ok(())
}

#[cfg(feature = "sqlite")]
async fn create_private_file(path: &Path) -> Result<(), StorageError> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    match options.open(path).await {
        Ok(_) => Ok(()),
        // A concurrent creator won the race; its file is opened and checked.
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => Err(StorageError::Unavailable),
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDb {
        path: PathBuf,
    }

    impl TempDb {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            Self {
                path: std::env::temp_dir().join(format!(
                    "ocp-schema-{}-{label}-{nanos}.sqlite",
                    std::process::id()
                )),
            }
        }

        fn path(&self) -> &Path {
            &self.path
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

    async fn fresh_db(temp: &TempDb) {
        open_sqlite_file(temp.path()).await.expect("fresh schema");
    }

    async fn raw_exec(temp: &TempDb, sql: &str) {
        #[cfg(unix)]
        if !temp.path().exists() {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(temp.path())
                .expect("private raw test file");
        }
        let mut db = build_sqlite(Sqlite::open(temp.path()))
            .await
            .expect("raw open");
        toasty::sql::query(sql)
            .exec(&mut db)
            .await
            .expect("raw schema edit");
    }

    async fn assert_unavailable(temp: &TempDb, case: &str) {
        let result = open_sqlite_file(temp.path()).await;
        assert!(
            matches!(result, Err(StorageError::Unavailable)),
            "case={case}"
        );
    }

    #[tokio::test]
    async fn rejects_partial_schema_missing_table() {
        let temp = TempDb::new("missing-table");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE members").await;
        assert_unavailable(&temp, "missing-table").await;
    }

    #[tokio::test]
    async fn rejects_schema_missing_unique_constraint() {
        for (label, index) in [
            ("tokens-hash", "index_tokens_by_hash"),
            ("teams-name", "index_teams_by_name"),
            ("upstream-secret", "index_upstream_keys_by_secret"),
        ] {
            let temp = TempDb::new(label);
            fresh_db(&temp).await;
            raw_exec(&temp, &format!("DROP INDEX \"{index}\"")).await;
            assert_unavailable(&temp, label).await;
        }
    }

    #[tokio::test]
    async fn rejects_schema_missing_primary_key() {
        let temp = TempDb::new("missing-pk");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE members").await;
        raw_exec(
            &temp,
            "CREATE TABLE members (id TEXT NOT NULL, clerk_subject TEXT NOT NULL, email TEXT NOT NULL, display_name TEXT NOT NULL, role TEXT NOT NULL, enabled BOOLEAN NOT NULL)",
        )
        .await;
        assert_unavailable(&temp, "missing-pk").await;
    }

    #[tokio::test]
    async fn rejects_foreign_database() {
        let temp = TempDb::new("foreign");
        raw_exec(&temp, "CREATE TABLE foreign_rows (id TEXT PRIMARY KEY)").await;
        assert_unavailable(&temp, "foreign").await;
    }

    #[tokio::test]
    async fn rejects_directory_path() {
        let temp = TempDb::new("dir");
        std::fs::create_dir(temp.path()).expect("create directory");
        assert_unavailable(&temp, "directory").await;
        let _ = std::fs::remove_dir(temp.path());
    }

    #[tokio::test]
    async fn migrates_upstream_keys_missing_free_models_enabled() {
        use ocp_storage_contract::KeyPoolStore;

        let temp = TempDb::new("migrate-free-models");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE upstream_keys").await;
        raw_exec(
            &temp,
            "CREATE TABLE upstream_keys (
                id TEXT PRIMARY KEY NOT NULL,
                secret TEXT NOT NULL,
                enabled BOOLEAN NOT NULL,
                created_at_unix INTEGER NOT NULL,
                last_enabled_at_unix INTEGER NOT NULL,
                disable_cause TEXT
            )",
        )
        .await;
        raw_exec(
            &temp,
            "CREATE UNIQUE INDEX index_upstream_keys_by_secret ON upstream_keys (secret)",
        )
        .await;
        raw_exec(
            &temp,
            "INSERT INTO upstream_keys (id, secret, enabled, created_at_unix, last_enabled_at_unix, disable_cause)
             VALUES ('legacy-1', 'secret-legacy-1', 1, 1000, 1000, NULL)",
        )
        .await;

        let storage = open_sqlite_file(temp.path())
            .await
            .expect("migrates legacy upstream_keys");
        let keys = storage.list_upstream_keys().await.expect("list");
        assert_eq!(keys.len(), 1);
        assert_eq!(keys[0].id().as_str(), "legacy-1");
        assert!(
            keys[0].free_models_enabled(),
            "case=legacy-row-defaults-true"
        );

        // Re-opening after migration is idempotent.
        let reopened = open_sqlite_file(temp.path())
            .await
            .expect("idempotent reopen");
        let keys = reopened.list_upstream_keys().await.expect("list reopened");
        assert_eq!(keys.len(), 1);
        assert!(keys[0].free_models_enabled(), "case=reopen-still-true");
        assert!(!keys[0].trace_enabled(), "case=reopen-trace-false");
    }

    #[tokio::test]
    async fn migrates_legacy_tables_missing_trace_enabled_and_rollup_tables() {
        use ocp_kernel_accounts::UserId;
        use ocp_storage_contract::AccountStore;

        let temp = TempDb::new("migrate-trace-and-rollups");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE usage_rollups").await;
        raw_exec(&temp, "DROP TABLE usage_rollup_batches").await;
        raw_exec(&temp, "DROP TABLE members").await;
        raw_exec(
            &temp,
            "CREATE TABLE members (
                id TEXT PRIMARY KEY NOT NULL,
                clerk_subject TEXT NOT NULL,
                email TEXT NOT NULL,
                display_name TEXT NOT NULL,
                role TEXT NOT NULL,
                enabled BOOLEAN NOT NULL
            )",
        )
        .await;
        raw_exec(
            &temp,
            "INSERT INTO members (id, clerk_subject, email, display_name, role, enabled)
             VALUES ('alice', 'clerk_alice', 'alice@example.com', 'Alice', 'member', 1)",
        )
        .await;
        raw_exec(&temp, "DROP TABLE tokens").await;
        raw_exec(
            &temp,
            "CREATE TABLE tokens (
                id TEXT PRIMARY KEY NOT NULL,
                owner_id TEXT NOT NULL,
                name TEXT NOT NULL,
                hash TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at_unix INTEGER NOT NULL,
                last_used_at_unix INTEGER
            )",
        )
        .await;
        raw_exec(
            &temp,
            "CREATE UNIQUE INDEX index_tokens_by_hash ON tokens (hash)",
        )
        .await;

        let storage = open_sqlite_file(temp.path())
            .await
            .expect("migrates legacy schema");
        let member = storage
            .find_member(&UserId::new("alice"))
            .await
            .expect("find member")
            .expect("alice exists");
        assert!(!member.trace_enabled());

        // Reopen is idempotent.
        open_sqlite_file(temp.path())
            .await
            .expect("idempotent reopen");
    }

    #[tokio::test]
    async fn migrates_legacy_usage_rollups_without_provider_and_phase2_columns() {
        use ocp_storage_contract::{UsageGroup, UsageQuery, UsageStore};

        let temp = TempDb::new("migrate-rollups-v2");
        fresh_db(&temp).await;
        raw_exec(&temp, "DROP TABLE usage_rollups").await;
        raw_exec(
            &temp,
            "CREATE TABLE usage_rollups (
                utc_day TEXT NOT NULL,
                user_id TEXT NOT NULL,
                downstream_key_id TEXT NOT NULL,
                model TEXT NOT NULL,
                protocol TEXT NOT NULL,
                requests INTEGER NOT NULL,
                input_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                reasoning_tokens INTEGER NOT NULL,
                cache_read_tokens INTEGER NOT NULL,
                cache_write_tokens INTEGER NOT NULL,
                cost_micro_usd INTEGER NOT NULL,
                allowance INTEGER NOT NULL,
                PRIMARY KEY (utc_day, user_id, downstream_key_id, model, protocol)
            )",
        )
        .await;
        raw_exec(
            &temp,
            "INSERT INTO usage_rollups (
                utc_day, user_id, downstream_key_id, model, protocol,
                requests, input_tokens, output_tokens, reasoning_tokens,
                cache_read_tokens, cache_write_tokens, cost_micro_usd, allowance
            ) VALUES (
                '1970-01-01', 'alice', 'dk-1', 'claude-3-5', 'messages',
                5, 100, 50, 10, 20, 5, 500, 2
            )",
        )
        .await;

        let storage = open_sqlite_file(temp.path())
            .await
            .expect("migrates legacy usage_rollups");
        let rows = storage
            .query_usage(&UsageQuery::new(None, 0, 86_400_000, UsageGroup::ModelProvider).unwrap())
            .await
            .expect("query migrated rollups");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].group(), "claude-3-5|opencode-go");
        assert_eq!(rows[0].provider(), "opencode-go");
        assert_eq!(rows[0].requests(), 5);
        assert_eq!(rows[0].reasoning_tokens(), 10);
        assert_eq!(rows[0].cache_write_tokens(), 5);
        assert_eq!(rows[0].incomplete_requests(), 0);
        assert_eq!(rows[0].first_byte_count(), 0);

        // Reopen is idempotent.
        open_sqlite_file(temp.path())
            .await
            .expect("idempotent reopen");
    }
}
