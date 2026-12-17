//! Tests for idempotent usage-report ingestion.

use ocp_internal_api::{ProtocolWire, UsageRecordWire, UsageStatusWire};
use ocp_kernel_accounts::UserId;
use ocp_kernel_metering::UsageRecord;
use ocp_storage_contract::{StorageError, UsageAggregate, UsageQuery, UsageStore};
use ocp_storage_inmem::InMemoryStorage;

use super::{ReportDedupe, report};

fn wire_record(id: &str) -> UsageRecordWire {
    UsageRecordWire::new(
        id.to_owned(),
        1_700_000_000_000,
        "user-1".to_owned(),
        "key-1".to_owned(),
        "uk-1".to_owned(),
        "sess-1".to_owned(),
        ProtocolWire::Messages,
        UsageStatusWire::Completed,
        42,
    )
    .with_model(Some("model-a".to_owned()))
    .with_tokens(Some(10), Some(5), None, None, None)
    .with_cost_micro_usd(Some(7))
}

#[tokio::test]
async fn new_record_appends_exactly_once() {
    let storage = InMemoryStorage::new();
    let dedupe = ReportDedupe::new();
    report(&storage, &dedupe, &wire_record("ur-1"))
        .await
        .unwrap();
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .unwrap();
    assert_eq!(records.len(), 1, "case=appended");
    let record = &records[0];
    assert_eq!(record.id().as_str(), "ur-1", "case=id");
    assert_eq!(record.model(), Some("model-a"), "case=model");
    assert_eq!(record.input_tokens(), Some(10), "case=input");
    assert_eq!(record.cost().map(|cost| cost.value()), Some(7), "case=cost");
}

#[tokio::test]
async fn duplicate_record_id_is_success_noop() {
    let storage = InMemoryStorage::new();
    let dedupe = ReportDedupe::new();
    report(&storage, &dedupe, &wire_record("ur-2"))
        .await
        .unwrap();
    // At-least-once delivery retries the same record id; ingestion must not
    // double-append, and the retry still sees success.
    report(&storage, &dedupe, &wire_record("ur-2"))
        .await
        .unwrap();
    report(&storage, &dedupe, &wire_record("ur-2"))
        .await
        .unwrap();
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .unwrap();
    assert_eq!(records.len(), 1, "case=deduplicated");
}

#[tokio::test]
async fn distinct_ids_all_append() {
    let storage = InMemoryStorage::new();
    let dedupe = ReportDedupe::new();
    for index in 0..5 {
        report(
            &storage,
            &dedupe,
            &wire_record(&format!("ur-distinct-{index}")),
        )
        .await
        .unwrap();
    }
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .unwrap();
    assert_eq!(records.len(), 5, "case=distinct");
}

/// Storage wrapper that fails one append, then delegates normally.
struct FailOnceUsageStore {
    inner: InMemoryStorage,
    fail: std::sync::Mutex<bool>,
}

impl UsageStore for FailOnceUsageStore {
    async fn append_usage(&self, record: UsageRecord) -> Result<(), StorageError> {
        let should_fail = {
            let mut fail = self.fail.lock().expect("fail flag");
            std::mem::replace(&mut *fail, false)
        };
        if should_fail {
            return Err(StorageError::Unavailable);
        }
        self.inner.append_usage(record).await
    }

    async fn query_usage(&self, query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        self.inner.query_usage(query).await
    }

    async fn member_usage(
        &self,
        user: &UserId,
        limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        self.inner.member_usage(user, limit).await
    }
}

#[tokio::test]
async fn failed_append_does_not_poison_retry() {
    let storage = FailOnceUsageStore {
        inner: InMemoryStorage::new(),
        fail: std::sync::Mutex::new(true),
    };
    let dedupe = ReportDedupe::new();
    let first = report(&storage, &dedupe, &wire_record("ur-retry")).await;
    assert!(first.is_err(), "case=first-append-fails");
    report(&storage, &dedupe, &wire_record("ur-retry"))
        .await
        .expect("retry is not swallowed as a duplicate");
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .unwrap();
    assert_eq!(records.len(), 1, "case=retry-appended-once");
    // The successful retry is now deduplicated normally.
    report(&storage, &dedupe, &wire_record("ur-retry"))
        .await
        .unwrap();
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .unwrap();
    assert_eq!(records.len(), 1, "case=duplicate-after-success-noop");
}

#[tokio::test]
async fn duplicate_after_dedupe_reset_is_success_noop_and_stores_once() {
    let storage = InMemoryStorage::new();
    report(&storage, &ReportDedupe::new(), &wire_record("ur-restart"))
        .await
        .unwrap();
    // Simulates a service restart: the in-memory fast path is empty while the
    // durable store still holds the record. Storage conflict is a no-op.
    report(&storage, &ReportDedupe::new(), &wire_record("ur-restart"))
        .await
        .unwrap();
    let records = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .unwrap();
    assert_eq!(records.len(), 1, "case=stored-once");
}

/// Storage wrapper that always reports a conflict on append.
struct ConflictUsageStore;

impl UsageStore for ConflictUsageStore {
    async fn append_usage(&self, _record: UsageRecord) -> Result<(), StorageError> {
        Err(StorageError::Conflict)
    }

    async fn query_usage(&self, _query: &UsageQuery) -> Result<Vec<UsageAggregate>, StorageError> {
        Ok(Vec::new())
    }

    async fn member_usage(
        &self,
        _user: &UserId,
        _limit: usize,
    ) -> Result<Vec<UsageRecord>, StorageError> {
        Ok(Vec::new())
    }
}

#[tokio::test]
async fn storage_conflict_is_idempotent_success() {
    let storage = ConflictUsageStore;
    let dedupe = ReportDedupe::new();
    report(&storage, &dedupe, &wire_record("ur-conflict"))
        .await
        .expect("conflict means the record is already stored");
}
