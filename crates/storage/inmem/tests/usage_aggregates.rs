//! UsageStore aggregation tests: grouping, filtering, and the request-count
//! contract of docs/specs/core/05-admin-api.md.

mod util;

use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_core::ProtocolFamily;
use ocp_storage_contract::{UsageGroup, UsageQuery, UsageStore};
use ocp_storage_inmem::InMemoryStorage;
use util::{block_on, record, record_full};

fn query(user: Option<&str>, from: u64, to: u64, group: UsageGroup) -> UsageQuery {
    UsageQuery::new(user.map(ocp_kernel_accounts::UserId::new), from, to, group)
        .expect("valid query")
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
fn failed_records_never_count_as_requests() {
    // docs/specs/core/05-admin-api.md: `requests` counts completed and
    // incomplete exchanges only. Failed exchanges still contribute the
    // tokens, cost, and allowance they consumed upstream.
    let storage = InMemoryStorage::new();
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
        block_on(storage.append_usage(rec)).expect("append");
    }

    let rows =
        block_on(storage.query_usage(&query(None, 0, 1_000, UsageGroup::User))).expect("query");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.requests(), 2, "case=requests_exclude_failed");
    assert_eq!(row.input_tokens(), 22, "case=failed_tokens_still_sum");
    assert_eq!(row.cost_micro_usd(), 220, "case=failed_cost_still_sums");
}

#[test]
fn query_usage_groups_by_protocol() {
    let storage = InMemoryStorage::new();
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
        block_on(storage.append_usage(rec)).expect("ok");
    }

    let rows =
        block_on(storage.query_usage(&query(None, 0, 1_000, UsageGroup::Protocol))).expect("query");
    assert_eq!(rows.len(), 3);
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

#[test]
fn upsert_usage_rollups_is_idempotent_and_queries_by_downstream_key_and_day_model() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_storage_contract::UsageRollupDelta;

    const DAY_MS: u64 = 86_400_000;
    let storage = InMemoryStorage::new();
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

    assert!(block_on(storage.upsert_usage_rollups("batch-1", &[d1.clone(), d2])).expect("apply"));
    assert!(
        !block_on(storage.upsert_usage_rollups("batch-1", &[d1])).expect("duplicate noop"),
        "duplicate batch_id must return Ok(false)"
    );

    let by_key = block_on(storage.query_usage(&query(
        Some("alice"),
        0,
        3 * DAY_MS,
        UsageGroup::DownstreamKey,
    )))
    .expect("query by key");
    assert_eq!(by_key.len(), 2);
    let dk1 = by_key.iter().find(|r| r.group() == "dk-1").unwrap();
    assert_eq!(dk1.requests(), 3);
    assert_eq!(dk1.input_tokens(), 100);
    assert_eq!(dk1.cost_micro_usd(), 500);

    let by_day_model =
        block_on(storage.query_usage(&query(None, 0, 2 * DAY_MS, UsageGroup::DayModel)))
            .expect("query by day-model");
    assert_eq!(by_day_model.len(), 2);
    assert!(
        by_day_model
            .iter()
            .any(|r| r.group() == "1970-01-01|claude-3-5")
    );
    assert!(by_day_model.iter().any(|r| r.group() == "1970-01-02|"));
}

#[test]
fn query_usage_groups_by_provider_and_model_provider() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_storage_contract::UsageRollupDelta;

    const DAY_MS: u64 = 86_400_000;
    let storage = InMemoryStorage::new();
    block_on(storage.append_usage(record("r1", "alice", 100, "claude-3-5", 10, 20, 100)))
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
    block_on(storage.append_usage(no_model)).expect("ok");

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
    assert!(block_on(storage.upsert_usage_rollups("b-prov", &[d1, d2])).expect("rollup"));

    let by_provider = block_on(storage.query_usage(&query(None, 0, DAY_MS, UsageGroup::Provider)))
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

    let by_mp = block_on(storage.query_usage(&query(None, 0, DAY_MS, UsageGroup::ModelProvider)))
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

#[test]
fn query_usage_accumulates_phase2_ttft_tps_error_and_token_metrics() {
    use ocp_kernel_accounts::{DownstreamKeyId, UserId};
    use ocp_kernel_keypool::{KeyId, SessionId};
    use ocp_kernel_metering::{Attribution, MicroUsd, UsageRecord, UsageRecordId};
    use ocp_storage_contract::UsageRollupDelta;

    const DAY_MS: u64 = 86_400_000;
    let storage = InMemoryStorage::new();

    // Completed with first_byte_ms=100, total_ms=500 -> gen_ms=400, gen_output=40, cost=Some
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
    // Incomplete with first_byte_ms=None, total_ms=250 -> no gen_ms/gen_output, cost=None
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
    // Failed with first_byte_ms=50, total_ms=50 -> gen_ms=0 (not > fb), cost=None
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
        block_on(storage.append_usage(rec)).expect("append");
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
    assert!(block_on(storage.upsert_usage_rollups("b-p2", &[delta])).expect("rollup"));

    let rows =
        block_on(storage.query_usage(&query(None, 0, DAY_MS, UsageGroup::User))).expect("query");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.requests(), 6); // 2 from records + 4 from rollup
    assert_eq!(row.incomplete_requests(), 2); // 1 + 1
    assert_eq!(row.failed_requests(), 3); // 1 + 2
    assert_eq!(row.reasoning_tokens(), 19); // 12 + 2 + 5
    assert_eq!(row.cache_write_tokens(), 11); // 7 + 1 + 3
    assert_eq!(row.first_byte_ms_sum(), 450); // 100 + 50 + 300
    assert_eq!(row.first_byte_count(), 5); // 2 + 3
    assert_eq!(row.total_ms_sum(), 2000); // 500 + 250 + 50 + 1200
    assert_eq!(row.gen_ms_sum(), 1300); // 400 + 900
    assert_eq!(row.gen_output_tokens(), 115); // 40 + 75
    assert_eq!(row.cost_known_requests(), 5); // 1 + 4
}
