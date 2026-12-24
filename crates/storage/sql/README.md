# SQL storage

Durable SQL adapter for accounts, usage, quota, and upstream keys using Toasty (`sqlite`, `postgres`, `mysql`).

## Quick start

Open a database by URI with [`SqlStorage::open`].
Use [`SqlStorage::in_memory`] for SQLite in-memory tests.

```rust
use ocp_storage_contract::{AccountStore, StorageError};
use ocp_storage_sql::SqlStorage;

async fn run() -> Result<(), StorageError> {
    let storage = SqlStorage::open("sqlite:ocp.sqlite").await?;
    let _ = storage.list_members().await?;
    Ok(())
}
```

## Design

The adapter uses toasty 0.7 with URI-based backend selection (`sqlite:`, `postgres://`, `postgresql://`, `mysql://`).
SQLite uses one pooled connection; PostgreSQL and MySQL use Toasty's connection pool.
Multi-step writes run inside one transaction, except compaction, which commits per bounded chunk so auth reads are not blocked. Each roll-up commits together with the deletion of its sources.
PostgreSQL and MySQL write transactions run at READ COMMITTED. Counter merges lock their rows first, and idempotent batch writes retry a bounded number of times on `Conflict`.
Opening an old SQLite file finishes a provider-key rebuild that an earlier release left interrupted. When `usage_rollups` and `usage_rollups_new` hold different rows, open fails closed with both tables untouched; reconcile them by hand before reopening.
An absent SQLite file path creates a fresh file; a fresh schema creates all tables.
Existing databases validate tables, columns, nullability, primary keys, and unique constraints before use.
Partial, foreign, malformed, or constraint-missing databases fail closed with `StorageError::Unavailable`.
Fresh SQLite files use mode `0600` on Unix. Existing SQLite files must already deny group and other permission bits; open fails closed when they do not. Run `chmod 600 <path>` on an existing database before reopening.
TBD: how should schema evolution beyond the initial schema be applied? Toasty 0.7 migrations are not applied automatically.
The production console persists usage as rollups through `upsert_usage_rollups`; it never calls `append_usage`, so no per-request rows accumulate.
TBD: what usage retention policy applies? Rollup rows and any appended records are kept without eviction.
Token hashes persist as lowercase hex; only digests are stored.
Quota policies persist as canonical tab-separated text in dimension order. Legacy token dimensions are checked for shape, ignored on read, and dropped at the next policy write.
Empty policies persist as present entries with an empty encoding.
Downstream token plaintext never reaches the file; only the hex hash is stored.
Disable causes persist as encoded nullable text with fail-closed decoding.
Usage query bounds above `i64::MAX` are rejected as unreachable.
Corrupt stored rows decode to `StorageError::Unavailable`, never `InvalidInput`.
Secrets never enter adapter logs, errors, or `Debug` output.

## Tested behaviors

- Token lookup returns member/token pairs only for enabled owners and matching stored hashes.
- Member upserts round-trip identity, sync carried policies, and never clear operator-set policies; reads merge the policy store.
- Token creation rejects duplicate ids and hashes; revocation, touch, and listings round-trip.
- Private and team policies round-trip every dimension and bound, including empty policies.
- Team and membership listings use deterministic order; removal drops policy access.
- Team names are unique: collisions conflict without mutation; same-id updates keep their own name.
- Upstream key listings use deterministic id order and round-trip secrets, enablement, and disable causes.
- Secret duplicates conflict atomically; same-id re-upserts replace idempotently and carry disable causes; batch upserts validate ids and secrets against original state and apply atomically with no mutation on conflict.
- Disabling a key records the manual cause and preserves its last-enablement instant; enabling clears the cause and records the mutation instant.
- Invalid-credential latching is conditional and atomic: it requires an observation newer than last enablement, preserves last enablement, ignores stale observations, and keeps the manual cause on manually disabled keys.
- Usage appends persist every field, reject duplicate ids, and survive concurrent appends.
- Aggregation filters ranges and users, groups deterministically, saturates sums, and counts failed rows correctly.
- Member usage returns newest records first within the limit with deterministic id tiebreaks.
- Usage queries reject bounds above `i64::MAX`; representable bounds return records.
- Corrupt stored rows fail closed as `StorageError::Unavailable`.
- Reopening a file preserves all data, enablement, and disable causes; malformed or non-file paths fail closed, foreign or partial schemas and missing unique constraints fail closed, and absent paths create fresh files.
- Downstream token plaintext never appears in the database file; fresh files use mode `0600` on Unix, and existing files with group or other permission bits fail closed.
- Alias definitions and audit entries persist targets as JSON, revalidate on every write, order deterministically, and fail closed as `StorageError::Unavailable` on corrupt rows.
- The native-stop flag of a target round-trips, reads as on for rows written before it existed, and fails closed when corrupt.
- Alias ids compare case-sensitively on every backend: MySQL alias id columns are forced to `utf8mb4_bin` (the default collation is case-insensitive), while SQLite and PostgreSQL text comparison is exact. The default test run starts no MySQL service; the SQLite suite proves alias behavior and the MySQL DDL compiles under the `mysql` feature.
- Interrupted rollup rebuilds recover without losing rows, and ambiguous leftovers fail closed.
- Range, quota, and membership reads load only matching rows.
- A failed compaction keeps earlier chunks and conserves samples.
- Concurrent increments are never lost on PostgreSQL and MySQL. These tests are ignored by default; set `OCP_TEST_POSTGRES_URL` and `OCP_TEST_MYSQL_URL` to empty databases to run them.
- Legacy token quota dimensions are ignored on read; malformed ones fail closed.
