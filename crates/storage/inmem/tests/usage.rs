//! UsageStore member-read tests: ordering, round-trip, retention.

mod util;

use std::sync::Arc;

use ocp_storage_contract::{StorageError, UsageGroup, UsageQuery, UsageStore};
use ocp_storage_inmem::InMemoryStorage;
use util::{block_on, record};

#[test]
fn usage_query_rejects_empty_range() {
    let result = UsageQuery::new(None, 1_000, 1_000, UsageGroup::User);
    assert!(
        matches!(result, Err(StorageError::InvalidInput)),
        "empty range invalid"
    );
    let result = UsageQuery::new(None, 2_000, 1_000, UsageGroup::User);
    assert!(
        matches!(result, Err(StorageError::InvalidInput)),
        "inverted range invalid"
    );
}

#[test]
fn member_usage_returns_newest_first_bounded_by_limit() {
    let storage = InMemoryStorage::new();
    for index in 0..5u64 {
        let rec = record(
            &format!("r{index}"),
            "alice",
            1_000 + index * 100,
            "model-a",
            10,
            20,
            30,
        );
        block_on(storage.append_usage(rec)).expect("append");
    }
    let other = record("other", "bob", 9_999, "model-a", 1, 1, 1);
    block_on(storage.append_usage(other)).expect("append");

    let rows = block_on(storage.member_usage(&ocp_kernel_accounts::UserId::new("alice"), 3))
        .expect("member usage");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].id().as_str(), "r4", "newest first");
    assert_eq!(rows[1].id().as_str(), "r3");
    assert_eq!(rows[2].id().as_str(), "r2");
}

#[test]
fn member_usage_roundtrips_record_fields_exactly() {
    let storage = InMemoryStorage::new();
    let rec = record("r1", "alice", 1_234_567, "model-x", 111, 222, 987_654);
    block_on(storage.append_usage(rec)).expect("append");
    let rows = block_on(storage.member_usage(&ocp_kernel_accounts::UserId::new("alice"), 10))
        .expect("member usage");
    let got = &rows[0];
    assert_eq!(got.timestamp_unix_ms(), 1_234_567);
    assert_eq!(got.model(), Some("model-x"));
    assert_eq!(got.input_tokens(), Some(111));
    assert_eq!(got.output_tokens(), Some(222));
    assert_eq!(
        got.cost().map(|c| c.value()),
        Some(987_654),
        "cost roundtrips exactly"
    );
    assert_eq!(got.attribution().user_id().as_str(), "alice");
}

#[test]
fn concurrent_appends_are_all_counted() {
    let storage = Arc::new(InMemoryStorage::new());
    const THREADS: usize = 8;
    const PER_THREAD: usize = 50;
    std::thread::scope(|scope| {
        for thread in 0..THREADS {
            let storage = Arc::clone(&storage);
            scope.spawn(move || {
                for index in 0..PER_THREAD {
                    let rec = record(
                        &format!("t{thread}-r{index}"),
                        "alice",
                        100 + index as u64,
                        "m",
                        1,
                        1,
                        1,
                    );
                    block_on(storage.append_usage(rec)).expect("append");
                }
            });
        }
    });
    let rows = block_on(storage.member_usage(
        &ocp_kernel_accounts::UserId::new("alice"),
        THREADS * PER_THREAD + 1,
    ))
    .expect("member usage");
    assert_eq!(rows.len(), THREADS * PER_THREAD);
}

#[test]
fn member_usage_orders_by_timestamp_not_insertion_order() {
    // Records append at completion but carry the request-start timestamp:
    // a slow early request completes after a fast later one, so insertion
    // order inverts timestamps. Newest-first must follow the timestamps.
    let storage = InMemoryStorage::new();
    // r-slow started first (ts 100) but completes last.
    block_on(storage.append_usage(record("r-fast", "alice", 300, "m", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("r-mid", "alice", 200, "m", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("r-slow", "alice", 100, "m", 1, 1, 1))).expect("ok");

    let rows = block_on(storage.member_usage(&ocp_kernel_accounts::UserId::new("alice"), 10))
        .expect("member usage");
    let ids: Vec<&str> = rows.iter().map(|r| r.id().as_str()).collect();
    assert_eq!(
        ids,
        vec!["r-fast", "r-mid", "r-slow"],
        "case=timestamp_desc_despite_insertion_order"
    );
}
