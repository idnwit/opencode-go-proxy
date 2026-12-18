//! Tests for live ring-buffer usage reporting and idempotent rollup persistence.

use ocp_internal_api::{
    ProtocolWire, UsageRecordWire, UsageRollupEntryWire, UsageRollupRequest, UsageStatusWire,
};
use ocp_kernel_accounts::UserId;
use ocp_storage_contract::{UsageGroup, UsageQuery, UsageStore};
use ocp_storage_inmem::InMemoryStorage;

use super::{ReportDedupe, report, rollup};
use crate::ring_buffer::RequestRingBuffer;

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
    .with_provider("zen")
    .with_model(Some("model-a".to_owned()))
    .with_tokens(Some(10), Some(5), Some(2), Some(3), Some(1))
    .with_cost_micro_usd(Some(7))
    .with_request_body(Some(r#"{"prompt":"hi"}"#.to_owned()))
    .with_response_body(Some(r#"{"id":"resp-1"}"#.to_owned()))
}

#[tokio::test]
async fn new_record_pushes_to_ring_buffer_without_storage_write() {
    let storage = InMemoryStorage::new();
    let dedupe = ReportDedupe::new();
    let ring = RequestRingBuffer::new();
    report(&dedupe, &ring, &wire_record("ur-1")).await.unwrap();

    let all = ring.recent_all();
    assert_eq!(all.len(), 1, "case=pushed");
    let entry = &all[0];
    assert_eq!(entry.id, "ur-1", "case=id");
    assert_eq!(entry.provider, "zen", "case=provider");
    assert_eq!(entry.model.as_deref(), Some("model-a"), "case=model");
    assert_eq!(entry.input_tokens, Some(10), "case=input");
    assert_eq!(entry.cost_micro_usd, Some(7), "case=cost");
    assert_eq!(
        entry.request_body.as_deref(),
        Some(r#"{"prompt":"hi"}"#),
        "case=request-body"
    );
    assert_eq!(
        entry.response_body.as_deref(),
        Some(r#"{"id":"resp-1"}"#),
        "case=response-body"
    );
    assert_eq!(ring.get("ur-1").as_ref(), Some(entry), "case=get-by-id");
    assert_eq!(
        ring.recent_for_user(&UserId::new("user-1"), 10),
        vec![entry.clone()],
        "case=recent-for-user"
    );

    // No per-request row is written to durable storage.
    let stored = storage
        .member_usage(&UserId::new("user-1"), 10)
        .await
        .unwrap();
    assert!(stored.is_empty(), "case=no-storage-write");
}

#[tokio::test]
async fn duplicate_record_id_is_success_noop() {
    let dedupe = ReportDedupe::new();
    let ring = RequestRingBuffer::new();
    report(&dedupe, &ring, &wire_record("ur-2")).await.unwrap();
    report(&dedupe, &ring, &wire_record("ur-2")).await.unwrap();
    report(&dedupe, &ring, &wire_record("ur-2")).await.unwrap();
    assert_eq!(ring.recent_all().len(), 1, "case=deduplicated");
}

#[tokio::test]
async fn distinct_ids_all_push_newest_first() {
    let dedupe = ReportDedupe::new();
    let ring = RequestRingBuffer::new();
    for index in 0..5 {
        report(
            &dedupe,
            &ring,
            &wire_record(&format!("ur-distinct-{index}")),
        )
        .await
        .unwrap();
    }
    let recent = ring.recent_all();
    assert_eq!(recent.len(), 5, "case=distinct");
    assert_eq!(recent[0].id, "ur-distinct-4", "case=newest-first");
    assert_eq!(recent[4].id, "ur-distinct-0", "case=oldest-last");
}

#[tokio::test]
async fn ring_buffer_caps_at_1000_and_evicts_oldest() {
    let dedupe = ReportDedupe::new();
    let ring = RequestRingBuffer::new();
    for index in 0..1005 {
        report(&dedupe, &ring, &wire_record(&format!("ur-{index}")))
            .await
            .unwrap();
    }
    let recent = ring.recent_all();
    assert_eq!(recent.len(), 1000, "case=capped-at-1000");
    assert_eq!(recent[0].id, "ur-1004", "case=newest");
    assert_eq!(recent[999].id, "ur-5", "case=oldest-surviving");
    assert!(ring.get("ur-0").is_none(), "case=evicted");
    assert!(ring.get("ur-5").is_some(), "case=retained");
}

#[tokio::test]
async fn rollup_persists_deltas_and_dedupes_by_batch_id() {
    let storage = InMemoryStorage::new();
    let entry = UsageRollupEntryWire::new(
        "2023-11-15".to_owned(),
        "user-1".to_owned(),
        "key-1".to_owned(),
        Some("model-a".to_owned()),
        ProtocolWire::Messages,
        5,
        4,
        100,
        50,
        10,
        20,
        5,
        500,
        2,
    )
    .with_provider("zen")
    .with_extended_metrics(1, 1, 120, 4, 800, 600, 40, 3);

    let request = UsageRollupRequest::new("batch-1".to_owned(), vec![entry]);
    rollup(&storage, &request).await.unwrap();
    // Duplicate batch_id is an idempotent no-op.
    rollup(&storage, &request).await.unwrap();

    // 2023-11-15T00:00:00Z .. 2023-11-16T00:00:00Z
    let from_ms = 1_700_006_400_000;
    let to_ms = 1_700_092_800_000;
    let query = UsageQuery::new(
        Some(UserId::new("user-1")),
        from_ms,
        to_ms,
        UsageGroup::Model,
    )
    .unwrap();
    let rows = storage.query_usage(&query).await.unwrap();
    assert_eq!(rows.len(), 1, "case=one-model-row");
    let row = &rows[0];
    assert_eq!(row.group(), "model-a", "case=model");
    assert_eq!(row.provider(), "zen", "case=provider");
    assert_eq!(row.requests(), 4, "case=completed-or-incomplete");
    assert_eq!(row.incomplete_requests(), 1, "case=incomplete");
    assert_eq!(row.failed_requests(), 1, "case=failed");
    assert_eq!(row.input_tokens(), 100, "case=input");
    assert_eq!(row.output_tokens(), 50, "case=output");
    assert_eq!(row.reasoning_tokens(), 10, "case=reasoning");
    assert_eq!(row.cache_read_tokens(), 20, "case=cache-read");
    assert_eq!(row.cache_write_tokens(), 5, "case=cache-write");
    assert_eq!(row.cost_micro_usd(), 500, "case=cost");
    assert_eq!(row.allowance(), 2, "case=allowance");
    assert_eq!(row.first_byte_ms_sum(), 120, "case=fb-sum");
    assert_eq!(row.first_byte_count(), 4, "case=fb-count");
    assert_eq!(row.total_ms_sum(), 800, "case=total-ms");
    assert_eq!(row.gen_ms_sum(), 600, "case=gen-ms");
    assert_eq!(row.gen_output_tokens(), 40, "case=gen-output");
    assert_eq!(row.cost_known_requests(), 3, "case=cost-known");
}
