//! UsageStore contract tests: append, aggregation grouping, member reads.

mod util;

use std::sync::Arc;

use ocp_storage_contract::{StorageError, UsageGroup, UsageQuery, UsageStore};
use ocp_storage_inmem::InMemoryStorage;
use util::{block_on, record};

fn query(user: Option<&str>, from: u64, to: u64, group: UsageGroup) -> UsageQuery {
    UsageQuery::new(user.map(ocp_kernel_accounts::UserId::new), from, to, group)
        .expect("valid query")
}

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
fn query_usage_groups_by_user_with_sums() {
    let storage = InMemoryStorage::new();
    block_on(storage.append_usage(record("r1", "alice", 1_000, "m", 10, 20, 100))).expect("ok");
    block_on(storage.append_usage(record("r2", "alice", 2_000, "m", 5, 7, 50))).expect("ok");
    block_on(storage.append_usage(record("r3", "bob", 1_500, "m", 1, 1, 1))).expect("ok");

    let rows =
        block_on(storage.query_usage(&query(None, 0, 10_000, UsageGroup::User))).expect("query");
    assert_eq!(rows.len(), 2);
    let alice = rows
        .iter()
        .find(|r| r.group() == "alice")
        .expect("alice row");
    assert_eq!(alice.requests(), 2);
    assert_eq!(alice.input_tokens(), 15);
    assert_eq!(alice.output_tokens(), 27);
    assert_eq!(alice.cost_micro_usd(), 150);
    let bob = rows.iter().find(|r| r.group() == "bob").expect("bob row");
    assert_eq!(bob.requests(), 1);
}

#[test]
fn query_usage_filters_time_range_inclusive_start_exclusive_end() {
    let storage = InMemoryStorage::new();
    block_on(storage.append_usage(record("before", "alice", 999, "m", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("start", "alice", 1_000, "m", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("inside", "alice", 1_500, "m", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("end", "alice", 2_000, "m", 1, 1, 1))).expect("ok");

    let rows =
        block_on(storage.query_usage(&query(None, 1_000, 2_000, UsageGroup::User))).expect("query");
    assert_eq!(rows[0].requests(), 2, "start inclusive, end exclusive");
}

#[test]
fn query_usage_filters_by_user_when_present() {
    let storage = InMemoryStorage::new();
    block_on(storage.append_usage(record("r1", "alice", 100, "m", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("r2", "bob", 200, "m", 1, 1, 1))).expect("ok");

    let rows = block_on(storage.query_usage(&query(Some("alice"), 0, 1_000, UsageGroup::User)))
        .expect("query");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].group(), "alice");
}

#[test]
fn query_usage_groups_by_exact_model() {
    let storage = InMemoryStorage::new();
    block_on(storage.append_usage(record("r1", "alice", 100, "model-a", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("r2", "alice", 200, "model-b", 2, 2, 2))).expect("ok");
    block_on(storage.append_usage(record("r3", "alice", 300, "model-a", 3, 3, 3))).expect("ok");

    let rows =
        block_on(storage.query_usage(&query(None, 0, 1_000, UsageGroup::Model))).expect("query");
    assert_eq!(rows.len(), 2);
    let a = rows
        .iter()
        .find(|r| r.group() == "model-a")
        .expect("model-a row");
    assert_eq!(a.requests(), 2);
    assert_eq!(a.input_tokens(), 4);
}

#[test]
fn query_usage_groups_by_utc_day() {
    const DAY_MS: u64 = 86_400_000;
    let storage = InMemoryStorage::new();
    // 1970-01-01 12:00 and 1970-01-02 12:00 UTC.
    block_on(storage.append_usage(record("r1", "alice", DAY_MS / 2, "m", 1, 1, 1))).expect("ok");
    block_on(storage.append_usage(record("r2", "alice", DAY_MS + DAY_MS / 2, "m", 2, 2, 2)))
        .expect("ok");
    block_on(storage.append_usage(record("r3", "alice", DAY_MS / 2 + 100, "m", 4, 4, 4)))
        .expect("ok");

    let rows =
        block_on(storage.query_usage(&query(None, 0, 3 * DAY_MS, UsageGroup::Day))).expect("query");
    assert_eq!(rows.len(), 2);
    let day_one = rows
        .iter()
        .find(|r| r.group() == "1970-01-01")
        .expect("day one");
    assert_eq!(day_one.requests(), 2, "both first-day records grouped");
    assert_eq!(day_one.input_tokens(), 5);
    let day_two = rows
        .iter()
        .find(|r| r.group() == "1970-01-02")
        .expect("day two");
    assert_eq!(day_two.requests(), 1);
}

#[test]
fn query_usage_aggregate_rows_have_deterministic_order() {
    let storage = InMemoryStorage::new();
    for (index, user) in ["carol", "alice", "bob"].iter().enumerate() {
        block_on(storage.append_usage(record(&format!("r{index}"), user, 100, "m", 1, 1, 1)))
            .expect("ok");
    }
    let rows =
        block_on(storage.query_usage(&query(None, 0, 1_000, UsageGroup::User))).expect("query");
    let groups: Vec<&str> = rows.iter().map(|r| r.group()).collect();
    assert_eq!(groups, vec!["alice", "bob", "carol"], "sorted by group key");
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
