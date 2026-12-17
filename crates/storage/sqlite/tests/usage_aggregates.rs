//! UsageStore aggregation tests: grouping, filtering, and the request-count
//! contract of docs/specs/core/05-admin-api.md.

mod util;

use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{UsageGroup, UsageQuery, UsageStore};
use util::{record, record_full};

fn query(user: Option<&str>, from: u64, to: u64, group: UsageGroup) -> UsageQuery {
    UsageQuery::new(user.map(ocp_kernel_accounts::UserId::new), from, to, group)
        .expect("valid query")
}

#[tokio::test]
async fn query_usage_groups_by_user_with_sums() {
    let storage = util::storage().await;
    storage
        .append_usage(record("r1", "alice", 1_000, "m", 10, 20, 100))
        .await
        .expect("ok");
    storage
        .append_usage(record("r2", "alice", 2_000, "m", 5, 7, 50))
        .await
        .expect("ok");
    storage
        .append_usage(record("r3", "bob", 1_500, "m", 1, 1, 1))
        .await
        .expect("ok");

    let rows = storage
        .query_usage(&query(None, 0, 10_000, UsageGroup::User))
        .await
        .expect("query");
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

#[tokio::test]
async fn query_usage_filters_time_range_inclusive_start_exclusive_end() {
    let storage = util::storage().await;
    storage
        .append_usage(record("before", "alice", 999, "m", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("start", "alice", 1_000, "m", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("inside", "alice", 1_500, "m", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("end", "alice", 2_000, "m", 1, 1, 1))
        .await
        .expect("ok");

    let rows = storage
        .query_usage(&query(None, 1_000, 2_000, UsageGroup::User))
        .await
        .expect("query");
    assert_eq!(rows[0].requests(), 2, "start inclusive, end exclusive");
}

#[tokio::test]
async fn query_usage_filters_by_user_when_present() {
    let storage = util::storage().await;
    storage
        .append_usage(record("r1", "alice", 100, "m", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("r2", "bob", 200, "m", 1, 1, 1))
        .await
        .expect("ok");

    let rows = storage
        .query_usage(&query(Some("alice"), 0, 1_000, UsageGroup::User))
        .await
        .expect("query");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].group(), "alice");
}

#[tokio::test]
async fn query_usage_groups_by_exact_model() {
    let storage = util::storage().await;
    storage
        .append_usage(record("r1", "alice", 100, "model-a", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("r2", "alice", 200, "model-b", 2, 2, 2))
        .await
        .expect("ok");
    storage
        .append_usage(record("r3", "alice", 300, "model-a", 3, 3, 3))
        .await
        .expect("ok");

    let rows = storage
        .query_usage(&query(None, 0, 1_000, UsageGroup::Model))
        .await
        .expect("query");
    assert_eq!(rows.len(), 2);
    let a = rows
        .iter()
        .find(|r| r.group() == "model-a")
        .expect("model-a row");
    assert_eq!(a.requests(), 2);
    assert_eq!(a.input_tokens(), 4);
}

#[tokio::test]
async fn query_usage_groups_by_utc_day() {
    const DAY_MS: u64 = 86_400_000;
    let storage = util::storage().await;
    // 1970-01-01 12:00 and 1970-01-02 12:00 UTC.
    storage
        .append_usage(record("r1", "alice", DAY_MS / 2, "m", 1, 1, 1))
        .await
        .expect("ok");
    storage
        .append_usage(record("r2", "alice", DAY_MS + DAY_MS / 2, "m", 2, 2, 2))
        .await
        .expect("ok");
    storage
        .append_usage(record("r3", "alice", DAY_MS / 2 + 100, "m", 4, 4, 4))
        .await
        .expect("ok");

    let rows = storage
        .query_usage(&query(None, 0, 3 * DAY_MS, UsageGroup::Day))
        .await
        .expect("query");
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

#[tokio::test]
async fn query_usage_aggregate_rows_have_deterministic_order() {
    let storage = util::storage().await;
    for (index, user) in ["carol", "alice", "bob"].iter().enumerate() {
        storage
            .append_usage(record(&format!("r{index}"), user, 100, "m", 1, 1, 1))
            .await
            .expect("ok");
    }
    let rows = storage
        .query_usage(&query(None, 0, 1_000, UsageGroup::User))
        .await
        .expect("query");
    let groups: Vec<&str> = rows.iter().map(|r| r.group()).collect();
    assert_eq!(groups, vec!["alice", "bob", "carol"], "sorted by group key");
}

#[tokio::test]
async fn failed_records_never_count_as_requests() {
    // docs/specs/core/05-admin-api.md: `requests` counts completed and
    // incomplete exchanges only. Failed exchanges still contribute the
    // tokens, cost, and allowance they consumed upstream.
    let storage = util::storage().await;
    let completed = record("done", "alice", 100, "m", 10, 20, 100);
    let incomplete = record_full(
        "partial",
        "alice",
        200,
        "m",
        5,
        5,
        50,
        ProtocolFamily::OpenAiChatCompletions,
        UsageStatus::Incomplete,
    );
    let failed = record_full(
        "failed",
        "alice",
        300,
        "m",
        7,
        7,
        70,
        ProtocolFamily::OpenAiChatCompletions,
        UsageStatus::Failed,
    );
    for rec in [completed, incomplete, failed] {
        storage.append_usage(rec).await.expect("append");
    }

    let rows = storage
        .query_usage(&query(None, 0, 1_000, UsageGroup::User))
        .await
        .expect("query");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.requests(), 2, "case=requests_exclude_failed");
    assert_eq!(row.input_tokens(), 22, "case=failed_tokens_still_sum");
    assert_eq!(row.cost_micro_usd(), 220, "case=failed_cost_still_sums");
    assert_eq!(row.allowance(), 54, "case=failed_allowance_still_sums");
}

#[tokio::test]
async fn query_usage_groups_by_protocol() {
    let storage = util::storage().await;
    for (id, protocol) in [
        ("r1", ProtocolFamily::OpenAiChatCompletions),
        ("r2", ProtocolFamily::AnthropicMessages),
        ("r3", ProtocolFamily::OpenAiResponses),
        ("r4", ProtocolFamily::AnthropicMessages),
    ] {
        let rec = record_full(
            id,
            "alice",
            100,
            "m",
            1,
            1,
            1,
            protocol,
            UsageStatus::Completed,
        );
        storage.append_usage(rec).await.expect("ok");
    }

    let rows = storage
        .query_usage(&query(None, 0, 1_000, UsageGroup::Protocol))
        .await
        .expect("query");
    assert_eq!(rows.len(), 3);
    let order: Vec<&str> = rows.iter().map(|row| row.group()).collect();
    assert_eq!(
        order,
        vec!["chat-completions", "messages", "responses"],
        "case=protocol_group_order"
    );
    let messages = rows
        .iter()
        .find(|r| r.group() == "messages")
        .expect("messages row");
    assert_eq!(messages.requests(), 2, "case=messages_count");
    for group in ["responses", "chat-completions"] {
        let row = rows
            .iter()
            .find(|r| r.group() == group)
            .expect("protocol row");
        assert_eq!(row.requests(), 1, "case={group}_count");
    }
}

#[tokio::test]
async fn aggregation_sums_saturate_at_u64_max() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_kernel_keypool::{KeyId, SessionId};
    use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId, UsageStatus};

    fn maximal_record(id: &str, timestamp: u64) -> UsageRecord {
        UsageRecord::from_parts(
            UsageRecordId::new(id),
            timestamp,
            Attribution::new(
                UserId::new("alice"),
                DownstreamKeyId::new("dk"),
                KeyId::new("uk"),
                SessionId::new("session"),
            ),
            ProtocolFamily::OpenAiChatCompletions,
            Some("m".to_owned()),
            Some(u64::MAX),
            Some(1),
            None,
            Some(u64::MAX),
            None,
            Some(MicroUsd::new(u64::MAX)),
            None,
            Some(u64::MAX),
            UsageStatus::Completed,
            None,
            0,
        )
    }

    let storage = util::storage().await;
    storage
        .append_usage(maximal_record("max-1", 100))
        .await
        .expect("append");
    storage
        .append_usage(maximal_record("max-2", 200))
        .await
        .expect("append");
    let rows = storage
        .query_usage(&query(None, 0, 1_000, UsageGroup::User))
        .await
        .expect("query");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.requests(), 2);
    assert_eq!(row.input_tokens(), u64::MAX, "case=saturating_tokens");
    assert_eq!(row.output_tokens(), 2);
    assert_eq!(
        row.cache_read_tokens(),
        u64::MAX,
        "case=saturating_cache_read"
    );
    assert_eq!(row.cost_micro_usd(), u64::MAX, "case=saturating_cost");
    assert_eq!(row.allowance(), u64::MAX, "case=saturating_allowance");
}
