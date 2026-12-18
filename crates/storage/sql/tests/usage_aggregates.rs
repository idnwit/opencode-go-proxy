//! UsageStore aggregation tests: grouping, filtering, and the request-count
//! contract of docs/specs/core/05-admin-api.md.
#![cfg(feature = "sqlite")]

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

#[tokio::test]
async fn upsert_usage_rollups_accumulates_idempotently_and_queries_groups() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_storage_contract::UsageRollupDelta;

    const DAY_MS: u64 = 86_400_000;
    let storage = util::storage().await;
    let d1 = UsageRollupDelta::new(
        "1970-01-01".to_owned(),
        UserId::new("alice"),
        DownstreamKeyId::new("dk-1"),
        Some("claude-3-5".to_owned()),
        ProtocolFamily::AnthropicMessages,
        3,
        100,
        50,
        10,
        20,
        5,
        500,
        2,
    );
    let d2 = UsageRollupDelta::new(
        "1970-01-01".to_owned(),
        UserId::new("alice"),
        DownstreamKeyId::new("dk-1"),
        Some("claude-3-5".to_owned()),
        ProtocolFamily::AnthropicMessages,
        2,
        40,
        20,
        0,
        5,
        0,
        200,
        1,
    );
    let d3 = UsageRollupDelta::new(
        "1970-01-02".to_owned(),
        UserId::new("alice"),
        DownstreamKeyId::new("dk-2"),
        None,
        ProtocolFamily::OpenAiResponses,
        1,
        10,
        5,
        0,
        0,
        0,
        50,
        0,
    );

    assert!(
        storage
            .upsert_usage_rollups("batch-1", &[d1.clone(), d3])
            .await
            .expect("batch-1")
    );
    assert!(
        !storage
            .upsert_usage_rollups("batch-1", &[d1])
            .await
            .expect("batch-1 duplicate"),
        "duplicate batch_id must return Ok(false)"
    );
    assert!(
        storage
            .upsert_usage_rollups("batch-2", &[d2])
            .await
            .expect("batch-2")
    );

    let by_key = storage
        .query_usage(&query(
            Some("alice"),
            0,
            3 * DAY_MS,
            UsageGroup::DownstreamKey,
        ))
        .await
        .expect("query by key");
    assert_eq!(by_key.len(), 2);
    let dk1 = by_key.iter().find(|r| r.group() == "dk-1").unwrap();
    assert_eq!(dk1.requests(), 5);
    assert_eq!(dk1.input_tokens(), 140);
    assert_eq!(dk1.output_tokens(), 70);
    assert_eq!(dk1.cache_read_tokens(), 25);
    assert_eq!(dk1.cost_micro_usd(), 700);
    assert_eq!(dk1.allowance(), 3);

    let by_day_model = storage
        .query_usage(&query(None, 0, 2 * DAY_MS, UsageGroup::DayModel))
        .await
        .expect("query by day-model");
    assert_eq!(by_day_model.len(), 2);
    assert!(
        by_day_model
            .iter()
            .any(|r| r.group() == "1970-01-01|claude-3-5")
    );
    assert!(by_day_model.iter().any(|r| r.group() == "1970-01-02|"));
}

#[tokio::test]
async fn query_usage_groups_by_provider_and_model_provider() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_storage_contract::UsageRollupDelta;

    const DAY_MS: u64 = 86_400_000;
    let storage = util::storage().await;
    storage
        .append_usage(record("r1", "alice", 100, "claude-3-5", 10, 20, 100))
        .await
        .expect("ok");
    let no_model = ocp_kernel_metering::UsageRecord::from_parts(
        ocp_kernel_metering::UsageRecordId::new("r2"),
        200,
        ocp_kernel_metering::Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("dk-1"),
            ocp_kernel_keypool::KeyId::new("uk-1"),
            ocp_kernel_keypool::SessionId::new("s-1"),
        ),
        ProtocolFamily::OpenAiResponses,
        None,
        Some(5),
        Some(5),
        None,
        None,
        None,
        None,
        None,
        None,
        UsageStatus::Completed,
        None,
        50,
    );
    storage.append_usage(no_model).await.expect("ok");

    let d1 = UsageRollupDelta::new(
        "1970-01-01".to_owned(),
        UserId::new("alice"),
        DownstreamKeyId::new("dk-1"),
        Some("gpt-4o".to_owned()),
        ProtocolFamily::OpenAiChatCompletions,
        2,
        30,
        40,
        0,
        0,
        0,
        300,
        0,
    )
    .with_provider("openai");
    let d2 = UsageRollupDelta::new(
        "1970-01-01".to_owned(),
        UserId::new("alice"),
        DownstreamKeyId::new("dk-1"),
        None,
        ProtocolFamily::OpenAiResponses,
        1,
        10,
        10,
        0,
        0,
        0,
        0,
        0,
    )
    .with_provider("openai");
    assert!(
        storage
            .upsert_usage_rollups("b-prov", &[d1, d2])
            .await
            .expect("rollup")
    );

    let by_provider = storage
        .query_usage(&query(None, 0, DAY_MS, UsageGroup::Provider))
        .await
        .expect("by provider");
    assert_eq!(by_provider.len(), 2);
    let og = by_provider
        .iter()
        .find(|r| r.group() == "opencode-go")
        .expect("opencode-go");
    assert_eq!(og.requests(), 2);
    assert_eq!(og.provider(), "opencode-go");
    let oai = by_provider
        .iter()
        .find(|r| r.group() == "openai")
        .expect("openai");
    assert_eq!(oai.requests(), 3);
    assert_eq!(oai.provider(), "openai");

    let by_mp = storage
        .query_usage(&query(None, 0, DAY_MS, UsageGroup::ModelProvider))
        .await
        .expect("by model_provider");
    let groups: Vec<&str> = by_mp.iter().map(|r| r.group()).collect();
    assert_eq!(
        groups,
        vec![
            "claude-3-5|opencode-go",
            "gpt-4o|openai",
            "—|openai",
            "—|opencode-go",
        ]
    );
}

#[tokio::test]
async fn query_usage_accumulates_phase2_ttft_tps_error_and_token_metrics() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_kernel_keypool::{KeyId, SessionId};
    use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId};
    use ocp_storage_contract::UsageRollupDelta;

    const DAY_MS: u64 = 86_400_000;
    let storage = util::storage().await;

    let r1 = UsageRecord::from_parts(
        UsageRecordId::new("r1"),
        100,
        Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("dk-1"),
            KeyId::new("uk-1"),
            SessionId::new("s-1"),
        ),
        ProtocolFamily::AnthropicMessages,
        Some("claude".to_owned()),
        Some(10),
        Some(40),
        Some(12),
        Some(3),
        Some(7),
        Some(MicroUsd::new(500)),
        None,
        None,
        UsageStatus::Completed,
        Some(100),
        500,
    );
    let r2 = UsageRecord::from_parts(
        UsageRecordId::new("r2"),
        200,
        Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("dk-1"),
            KeyId::new("uk-1"),
            SessionId::new("s-2"),
        ),
        ProtocolFamily::AnthropicMessages,
        Some("claude".to_owned()),
        Some(5),
        Some(15),
        Some(2),
        None,
        Some(1),
        None,
        None,
        None,
        UsageStatus::Incomplete,
        None,
        250,
    );
    let r3 = UsageRecord::from_parts(
        UsageRecordId::new("r3"),
        300,
        Attribution::new(
            UserId::new("alice"),
            DownstreamKeyId::new("dk-1"),
            KeyId::new("uk-1"),
            SessionId::new("s-3"),
        ),
        ProtocolFamily::AnthropicMessages,
        Some("claude".to_owned()),
        Some(2),
        Some(0),
        None,
        None,
        None,
        None,
        None,
        None,
        UsageStatus::Failed,
        Some(50),
        50,
    );
    for rec in [r1, r2, r3] {
        storage.append_usage(rec).await.expect("append");
    }

    let delta = UsageRollupDelta::new(
        "1970-01-01".to_owned(),
        UserId::new("alice"),
        DownstreamKeyId::new("dk-1"),
        Some("claude".to_owned()),
        ProtocolFamily::AnthropicMessages,
        4,
        20,
        80,
        5,
        10,
        3,
        1000,
        1,
    )
    .with_incomplete_requests(1)
    .with_failed_requests(2)
    .with_first_byte_ms_sum(300)
    .with_first_byte_count(3)
    .with_total_ms_sum(1200)
    .with_gen_ms_sum(900)
    .with_gen_output_tokens(75)
    .with_cost_known_requests(4);
    assert!(
        storage
            .upsert_usage_rollups("b-p2", &[delta])
            .await
            .expect("rollup")
    );

    let rows = storage
        .query_usage(&query(None, 0, DAY_MS, UsageGroup::User))
        .await
        .expect("query");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.requests(), 6);
    assert_eq!(row.incomplete_requests(), 2);
    assert_eq!(row.failed_requests(), 3);
    assert_eq!(row.reasoning_tokens(), 19);
    assert_eq!(row.cache_write_tokens(), 11);
    assert_eq!(row.first_byte_ms_sum(), 450);
    assert_eq!(row.first_byte_count(), 5);
    assert_eq!(row.total_ms_sum(), 2000);
    assert_eq!(row.gen_ms_sum(), 1300);
    assert_eq!(row.gen_output_tokens(), 115);
    assert_eq!(row.cost_known_requests(), 5);
}
