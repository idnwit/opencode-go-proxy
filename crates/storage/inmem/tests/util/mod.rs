// Shared across independent integration-test crates; each crate uses a
// different subset, so unused-in-one-crate functions are expected here.
#![allow(dead_code)]

//! Shared test utilities: a minimal executor and record factories.
//!
//! The async port methods never yield, so a noop-waker executor drives them
//! to completion without any runtime dependency.

use std::future::Future;
use std::pin::pin;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use ocp_kernel_accounts::{
    DownstreamKeyId, DownstreamToken, Member, PlaintextToken, Role, TokenName, TokenStatus, UserId,
    hash_token,
};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, UsageObservation};

struct NoopWake;

impl Wake for NoopWake {
    fn wake(self: Arc<Self>) {}
}

/// Drives a non-blocking future to completion.
pub fn block_on<F: Future>(future: F) -> F::Output {
    let waker = Waker::from(Arc::new(NoopWake));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);
    loop {
        match future.as_mut().poll(&mut context) {
            Poll::Ready(value) => return value,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

/// Creates a valid enabled member fixture.
pub fn member(id: &str) -> Member {
    Member::new(
        UserId::new(id),
        format!("clerk_{id}"),
        format!("{id}@example.com"),
        format!("Member {id}"),
        Role::Member,
        true,
        None,
    )
    .expect("fixture member is valid")
}

/// Creates a valid token fixture owned by `owner`; returns metadata and hash.
pub fn token(id: &str, owner: &UserId, secret: &str) -> DownstreamToken {
    let plaintext = PlaintextToken::new(secret).expect("fixture token shape is valid");
    DownstreamToken::new(
        DownstreamKeyId::new(id),
        owner.clone(),
        TokenName::new(format!("token-{id}")).expect("fixture name is valid"),
        hash_token(&plaintext),
        TokenStatus::Active,
        1_000,
        None,
    )
}

/// A valid 32-character lowercase alphanumeric token secret for fixtures.
pub fn secret(fill: char) -> String {
    format!("ocp_{}", fill.to_string().repeat(32))
}

/// Creates a usage record fixture with exact micro-USD cost roundtrip data.
pub fn record(
    id: &str,
    user: &str,
    timestamp_unix_ms: u64,
    model: &str,
    input: u64,
    output: u64,
    cost_micro: u64,
) -> UsageRecord {
    record_full(
        id,
        user,
        timestamp_unix_ms,
        model,
        input,
        output,
        cost_micro,
        ProtocolFamily::OpenAiChatCompletions,
        UsageStatus::Completed,
    )
}

/// Creates a usage record fixture with explicit protocol and status.
#[allow(clippy::too_many_arguments)]
pub fn record_full(
    id: &str,
    user: &str,
    timestamp_unix_ms: u64,
    model: &str,
    input: u64,
    output: u64,
    cost_micro: u64,
    protocol: ProtocolFamily,
    status: UsageStatus,
) -> UsageRecord {
    let cost = ObservedCost::from_decimal_lexeme(format!(
        "{}.{:06}",
        cost_micro / 1_000_000,
        cost_micro % 1_000_000
    ));
    let observation = UsageObservation::new(
        protocol,
        Some(model.to_owned()),
        ObservedTokens::new(Some(input), Some(output), None, None, None),
        Some(cost),
        Some("allowance-source".to_owned()),
        Some(ObservedCost::from_decimal_lexeme(format!(
            "{}.{:06}",
            (input + output) / 1_000_000,
            (input + output) % 1_000_000
        ))),
    );
    let attribution = Attribution::new(
        UserId::new(user),
        DownstreamKeyId::new(format!("key-{user}")),
        KeyId::new("upstream-key"),
        SessionId::new("session"),
    );
    let timing = RequestTiming::new(timestamp_unix_ms, Some(12), 34);
    record_from_observation(
        UsageRecordId::new(id),
        &observation,
        attribution,
        timing,
        status,
    )
    .expect("fixture record is valid")
}
