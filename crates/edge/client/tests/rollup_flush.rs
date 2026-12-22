//! Rollup delivery against a console that commits batches it never manages to
//! acknowledge. The console dedupes on batch id, so exactly-once accounting
//! holds only while a retried batch keeps its identity.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{Router, post};
use ocp_internal_api::{ServiceToken, UsageRollupRequest};
use ocp_internal_client::{
    InternalClient, REPORT_MAX_ATTEMPTS, UsageRollupAccumulator, UsageRollupFlusher,
};
use ocp_kernel_accounts::{DownstreamKeyId, UserId};
use ocp_kernel_keypool::{KeyId, SessionId};
use ocp_kernel_metering::{
    Attribution, RequestTiming, UsageRecord, UsageRecordId, UsageStatus, record_from_observation,
};
use ocp_pipeline_core::{ObservedTokens, ProtocolFamily, UsageObservation};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

/// How the fake console treats a posted batch.
#[derive(Clone, Copy)]
enum Ack {
    /// Commits and acknowledges.
    Ok,
    /// Commits, then answers this many posts with a server error.
    Fail(u32),
    /// Neither commits nor answers.
    Hang,
}

/// Fake console deduplicating commits by batch id.
#[derive(Clone)]
struct Console {
    ack: Arc<Mutex<Ack>>,
    committed: Arc<Mutex<HashMap<String, u64>>>,
}

impl Console {
    async fn spawn(ack: Ack) -> (Self, InternalClient) {
        let console = Self {
            ack: Arc::new(Mutex::new(ack)),
            committed: Arc::default(),
        };
        let app = Router::new()
            .route("/proxy/usage/rollup", post(rollup))
            .with_state(console.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let base = format!("http://{}", listener.local_addr().expect("addr"));
        tokio::spawn(async move { axum::serve(listener, app).await.expect("serve") });
        let token = ServiceToken::new(TOKEN).expect("token");
        (console, InternalClient::new(base, token).expect("client"))
    }

    fn set(&self, ack: Ack) {
        *self.ack.lock().expect("ack") = ack;
    }

    fn total(&self) -> u64 {
        self.committed.lock().expect("committed").values().sum()
    }
}

async fn rollup(
    State(console): State<Console>,
    Json(request): Json<UsageRollupRequest>,
) -> Response {
    if matches!(*console.ack.lock().expect("ack"), Ack::Hang) {
        return std::future::pending().await;
    }
    let requests = request.entries().iter().map(|entry| entry.requests()).sum();
    console
        .committed
        .lock()
        .expect("committed")
        .entry(request.batch_id().to_owned())
        .or_insert(requests);
    let ack = {
        let mut ack = console.ack.lock().expect("ack");
        let current = *ack;
        if let Ack::Fail(left) = current {
            *ack = if left > 1 {
                Ack::Fail(left - 1)
            } else {
                Ack::Ok
            };
        }
        current
    };
    match ack {
        Ack::Fail(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        Ack::Ok | Ack::Hang => Json(serde_json::json!({})).into_response(),
    }
}

fn record() -> UsageRecord {
    let observation = UsageObservation::new(
        ProtocolFamily::OpenAiChatCompletions,
        Some("gpt-test".to_owned()),
        ObservedTokens::new(Some(10), Some(20), None, None, None),
        None,
        None,
        None,
    );
    record_from_observation(
        UsageRecordId::new("ur-1"),
        &observation,
        Attribution::new(
            UserId::new("user-1"),
            DownstreamKeyId::new("dk-1"),
            KeyId::new("uk-1"),
            SessionId::new("sess-1"),
        ),
        RequestTiming::new(1_700_000_000_000, Some(100), 1_200),
        UsageStatus::Completed,
    )
    .expect("record")
}

#[tokio::test]
async fn committed_but_unacknowledged_batch_never_double_counts() {
    let (console, client) = Console::spawn(Ack::Fail(REPORT_MAX_ATTEMPTS)).await;
    let accumulator = Arc::new(UsageRollupAccumulator::new());
    let mut flusher = UsageRollupFlusher::new(client, Arc::clone(&accumulator));

    accumulator.record(&record());
    assert!(!flusher.flush().await, "case=retries-exhausted");
    // Usage keeps arriving while the first batch waits for its resend.
    accumulator.record(&record());
    accumulator.record(&record());
    assert!(flusher.flush().await, "case=recovered");

    assert_eq!(console.total(), 3, "case=each-request-counted-once");
    let batches = console.committed.lock().expect("committed").len();
    assert_eq!(batches, 2, "case=new-usage-rides-its-own-batch");
}

#[tokio::test]
async fn cancelled_flush_keeps_the_batch_for_the_next_one() {
    let (console, client) = Console::spawn(Ack::Hang).await;
    let accumulator = Arc::new(UsageRollupAccumulator::new());
    let mut flusher = UsageRollupFlusher::new(client, Arc::clone(&accumulator));

    accumulator.record(&record());
    let cancelled = tokio::time::timeout(Duration::from_millis(300), flusher.flush()).await;
    assert!(cancelled.is_err(), "case=flush-cancelled-mid-send");
    assert_eq!(console.total(), 0, "case=nothing-committed-yet");

    console.set(Ack::Ok);
    assert!(flusher.flush().await, "case=resent");
    assert_eq!(console.total(), 1, "case=usage-survives-the-cancel");
}
