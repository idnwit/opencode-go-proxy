use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_pipeline_core::ProtocolFamily;

use super::*;
use crate::{Attribution, MicroUsd, UsageRecordId};

fn record(
    status: UsageStatus,
    cost: Option<u64>,
    first_byte_ms: Option<u64>,
    total_ms: u64,
) -> UsageRecord {
    UsageRecord::from_parts(
        UsageRecordId::new("r"),
        0,
        Attribution::new(
            UserId::new("u"),
            DownstreamKeyId::new("d"),
            KeyId::new("k"),
            SessionId::new("s"),
        ),
        ProtocolFamily::OpenAiResponses,
        Some("m".to_owned()),
        Some(10),
        Some(20),
        Some(3),
        Some(4),
        Some(5),
        cost.map(MicroUsd::new),
        None,
        Some(7),
        status,
        first_byte_ms,
        total_ms,
    )
}

#[test]
fn a_record_counts_by_status_cost_and_observed_first_byte() {
    let tokens = UsageCounters {
        input_tokens: 10,
        output_tokens: 20,
        reasoning_tokens: 3,
        cache_read_tokens: 4,
        cache_write_tokens: 5,
        allowance: 7,
        total_ms_sum: 100,
        ..UsageCounters::default()
    };
    let cases = [
        (
            "completed",
            record(UsageStatus::Completed, Some(9), Some(40), 100),
            UsageCounters {
                requests: 1,
                cost_micro_usd: 9,
                cost_known_requests: 1,
                first_byte_ms_sum: 40,
                first_byte_count: 1,
                gen_ms_sum: 60,
                gen_output_tokens: 20,
                ..tokens
            },
        ),
        (
            "incomplete-with-zero-cost",
            record(UsageStatus::Incomplete, Some(0), None, 100),
            UsageCounters {
                requests: 1,
                incomplete_requests: 1,
                cost_known_requests: 1,
                ..tokens
            },
        ),
        (
            "failed-keeps-usage",
            record(UsageStatus::Failed, None, None, 100),
            UsageCounters {
                failed_requests: 1,
                ..tokens
            },
        ),
        (
            "no-generation-time",
            record(UsageStatus::Completed, None, Some(100), 100),
            UsageCounters {
                requests: 1,
                first_byte_ms_sum: 100,
                first_byte_count: 1,
                ..tokens
            },
        ),
    ];
    for (name, record, want) in cases {
        let mut got = UsageCounters::default();
        got.record(&record);
        assert_eq!(got, want, "case={name}");
    }
}

#[test]
fn merging_adds_and_saturates() {
    let mut total = UsageCounters {
        requests: 1,
        cost_micro_usd: u64::MAX - 1,
        ..UsageCounters::default()
    };
    total.merge(&UsageCounters {
        requests: 2,
        cost_micro_usd: 5,
        gen_ms_sum: 4,
        ..UsageCounters::default()
    });
    let want = UsageCounters {
        requests: 3,
        cost_micro_usd: u64::MAX,
        gen_ms_sum: 4,
        ..UsageCounters::default()
    };
    assert_eq!(total, want);
}
