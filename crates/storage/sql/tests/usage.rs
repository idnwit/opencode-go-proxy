//! UsageStore member-read tests: ordering, round-trip, conflicts, concurrency.
#![cfg(feature = "sqlite")]

mod util;

use std::sync::Arc;

use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId, UsageStatus};
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{StorageError, UsageGroup, UsageQuery, UsageStore};
use ocp_storage_sql::SqlStorage;
use util::record;

#[tokio::test]
async fn usage_query_rejects_empty_range() {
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

#[tokio::test]
async fn member_usage_returns_newest_first_bounded_by_limit() {
    let storage = util::storage().await;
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
        storage.append_usage(rec).await.expect("append");
    }
    let other = record("other", "bob", 9_999, "model-a", 1, 1, 1);
    storage.append_usage(other).await.expect("append");

    let rows = storage
        .member_usage(&UserId::new("alice"), 3)
        .await
        .expect("member usage");
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].id().as_str(), "r4", "newest first");
    assert_eq!(rows[1].id().as_str(), "r3");
    assert_eq!(rows[2].id().as_str(), "r2");

    let empty = storage
        .member_usage(&UserId::new("alice"), 0)
        .await
        .expect("zero limit");
    assert!(empty.is_empty(), "case=zero_limit_empty");
}

#[tokio::test]
async fn member_usage_roundtrips_record_fields_exactly() {
    let storage = util::storage().await;
    let rec = record("r1", "alice", 1_234_567, "model-x", 111, 222, 987_654);
    storage.append_usage(rec).await.expect("append");
    let rows = storage
        .member_usage(&UserId::new("alice"), 10)
        .await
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

#[tokio::test]
async fn member_usage_roundtrips_all_optional_fields() {
    let storage = util::storage().await;
    let full = UsageRecord::from_parts(
        UsageRecordId::new("full"),
        12_345,
        Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("dk-1"),
            KeyId::new("uk-1"),
            SessionId::new("session-1"),
        ),
        ProtocolFamily::OpenAiResponses,
        Some("model-all".to_owned()),
        Some(1),
        Some(2),
        Some(3),
        Some(4),
        Some(5),
        Some(MicroUsd::new(6_000_001)),
        Some("billing-src".to_owned()),
        Some(7),
        UsageStatus::Incomplete,
        Some(8),
        9,
    );
    storage.append_usage(full).await.expect("append full");
    let sparse = UsageRecord::from_parts(
        UsageRecordId::new("sparse"),
        23_456,
        Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("dk-2"),
            KeyId::new("uk-2"),
            SessionId::new("session-2"),
        ),
        ProtocolFamily::AnthropicMessages,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        None,
        UsageStatus::Completed,
        None,
        0,
    );
    storage.append_usage(sparse).await.expect("append sparse");

    let rows = storage
        .member_usage(&UserId::new("alice"), 10)
        .await
        .expect("member usage");
    assert_eq!(rows.len(), 2);
    let sparse_row = &rows[0];
    assert_eq!(sparse_row.id().as_str(), "sparse");
    assert_eq!(sparse_row.timestamp_unix_ms(), 23_456);
    assert_eq!(sparse_row.protocol(), ProtocolFamily::AnthropicMessages);
    assert_eq!(sparse_row.model(), None);
    assert_eq!(sparse_row.input_tokens(), None);
    assert_eq!(sparse_row.output_tokens(), None);
    assert_eq!(sparse_row.reasoning_tokens(), None);
    assert_eq!(sparse_row.cache_read_tokens(), None);
    assert_eq!(sparse_row.cache_write_tokens(), None);
    assert_eq!(sparse_row.cost(), None);
    assert_eq!(sparse_row.billing_source(), None);
    assert_eq!(sparse_row.allowance(), None);
    assert_eq!(sparse_row.status(), UsageStatus::Completed);
    assert_eq!(sparse_row.first_byte_ms(), None);
    assert_eq!(sparse_row.total_ms(), 0);
    assert_eq!(
        sparse_row.attribution().downstream_key_id().as_str(),
        "dk-2"
    );
    assert_eq!(sparse_row.attribution().upstream_key_id().as_str(), "uk-2");
    assert_eq!(sparse_row.attribution().session_id().as_str(), "session-2");

    let full_row = &rows[1];
    assert_eq!(full_row.id().as_str(), "full");
    assert_eq!(full_row.timestamp_unix_ms(), 12_345);
    assert_eq!(full_row.protocol(), ProtocolFamily::OpenAiResponses);
    assert_eq!(full_row.model(), Some("model-all"));
    assert_eq!(full_row.input_tokens(), Some(1));
    assert_eq!(full_row.output_tokens(), Some(2));
    assert_eq!(full_row.reasoning_tokens(), Some(3));
    assert_eq!(full_row.cache_read_tokens(), Some(4));
    assert_eq!(full_row.cache_write_tokens(), Some(5));
    assert_eq!(full_row.cost().map(|c| c.value()), Some(6_000_001));
    assert_eq!(full_row.billing_source(), Some("billing-src"));
    assert_eq!(full_row.allowance(), Some(7));
    assert_eq!(full_row.status(), UsageStatus::Incomplete);
    assert_eq!(full_row.first_byte_ms(), Some(8));
    assert_eq!(full_row.total_ms(), 9);
    assert_eq!(full_row.attribution().downstream_key_id().as_str(), "dk-1");
    assert_eq!(full_row.attribution().upstream_key_id().as_str(), "uk-1");
    assert_eq!(full_row.attribution().session_id().as_str(), "session-1");
}

#[tokio::test]
async fn duplicate_record_id_conflicts_atomically() {
    let storage = util::storage().await;
    let original = record("dup", "alice", 100, "model-a", 10, 20, 30);
    storage.append_usage(original).await.expect("first append");
    let duplicate = record("dup", "alice", 200, "model-b", 99, 99, 99);
    let error = storage
        .append_usage(duplicate)
        .await
        .expect_err("duplicate id conflicts");
    assert_eq!(error, StorageError::Conflict, "case=duplicate_usage_id");

    let rows = storage
        .member_usage(&UserId::new("alice"), 10)
        .await
        .expect("member usage");
    assert_eq!(rows.len(), 1, "case=rejected_write_stores_nothing");
    assert_eq!(rows[0].timestamp_unix_ms(), 100);
    assert_eq!(rows[0].model(), Some("model-a"));
    assert_eq!(rows[0].input_tokens(), Some(10));
}

#[tokio::test]
async fn concurrent_appends_are_all_counted() {
    let storage = Arc::new(
        SqlStorage::in_memory()
            .await
            .expect("in-memory sqlite schema builds"),
    );
    const TASKS: usize = 8;
    const PER_TASK: usize = 25;
    let mut handles = Vec::new();
    for task in 0..TASKS {
        let storage = Arc::clone(&storage);
        handles.push(tokio::spawn(async move {
            for index in 0..PER_TASK {
                let rec = record(
                    &format!("t{task}-r{index}"),
                    "alice",
                    100 + index as u64,
                    "m",
                    1,
                    1,
                    1,
                );
                storage.append_usage(rec).await.expect("append");
            }
        }));
    }
    for handle in handles {
        handle.await.expect("task joins");
    }
    let rows = storage
        .member_usage(&UserId::new("alice"), TASKS * PER_TASK + 1)
        .await
        .expect("member usage");
    assert_eq!(rows.len(), TASKS * PER_TASK);
}

#[tokio::test]
async fn member_usage_orders_by_timestamp_not_insertion_order() {
    // Records append at completion but carry the request-start timestamp:
    // a slow early request completes after a fast later one, so insertion
    // order inverts timestamps. Newest-first must follow the timestamps.
    let storage = util::storage().await;
    // r-slow started first (ts 100) but completes last.
    storage
        .append_usage(record("r-fast", "alice", 300, "m", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("r-mid", "alice", 200, "m", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("r-slow", "alice", 100, "m", 1, 1, 1))
        .await
        .expect("ok");

    let rows = storage
        .member_usage(&UserId::new("alice"), 10)
        .await
        .expect("member usage");
    let ids: Vec<&str> = rows.iter().map(|r| r.id().as_str()).collect();
    assert_eq!(
        ids,
        vec!["r-fast", "r-mid", "r-slow"],
        "case=timestamp_desc_despite_insertion_order"
    );
}

#[tokio::test]
async fn member_usage_ties_break_by_record_id_descending() {
    let storage = util::storage().await;
    for id in ["a", "c", "b"] {
        storage
            .append_usage(record(id, "alice", 500, "m", 1, 1, 1))
            .await
            .expect("append");
    }
    let rows = storage
        .member_usage(&UserId::new("alice"), 10)
        .await
        .expect("member usage");
    let ids: Vec<&str> = rows.iter().map(|row| row.id().as_str()).collect();
    assert_eq!(ids, vec!["c", "b", "a"], "case=tiebreak_id_desc");
}

#[tokio::test]
async fn usage_query_rejects_unreachable_bounds() {
    let cases = [
        ("u64_max_end", 0, u64::MAX),
        ("i64_max_plus_one_end", 0, i64::MAX as u64 + 1),
        ("i64_max_plus_one_start", i64::MAX as u64 + 1, u64::MAX),
    ];
    for (name, from, to) in cases {
        let result = UsageQuery::new(None, from, to, UsageGroup::User);
        assert!(
            matches!(result, Err(StorageError::InvalidInput)),
            "case={name}"
        );
    }
    let storage = util::storage().await;
    storage
        .append_usage(record("r1", "alice", 100, "model-a", 1, 1, 1))
        .await
        .expect("append");
    let max = UsageQuery::new(None, 0, i64::MAX as u64, UsageGroup::User)
        .expect("i64 max bound is representable");
    let rows = storage.query_usage(&max).await.expect("query");
    assert_eq!(rows.len(), 1, "case=i64_max_bound_returns_records");
}
