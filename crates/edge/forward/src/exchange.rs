//! The downstream-facing forwarding exchange: direct-pull streaming with
//! shadow metering, exactly-once usage finalization, and drop-propagated
//! cancellation.
//!
//! Cancellation is behavior (`.rules/verification.md` rule 8): dropping the
//! exchange — downstream disconnect, transport teardown — drops the upstream
//! exchange with it, which aborts the upstream connection; the finalized
//! `incomplete` record still reaches the sink because the sink is synchronous.
//! Explicit `cancel` is the graceful form of the same path.

use ocp_edge_api::{InferenceExchange, InferenceResponseHead, ProxyError};
use ocp_kernel_metering::UsageStatus;
use ocp_upstream_contract::UpstreamExchange;

use crate::ops::OpsCounters;
use crate::shadow::MeterShadow;
use crate::usage::{UsageFacts, finalize};
use crate::{ClockFn, IdGenFn};
use ocp_edge_api::UsageSink;

/// One live forwarding exchange.
///
/// `next_chunk` forwards the exact upstream bytes in order; the shadow
/// metering copy never alters them. The stream ends at upstream EOF. A
/// mid-stream upstream failure finalizes the usage record `failed` and
/// surfaces as an error: the downstream transport boundary carries typed
/// stream errors, so the transport aborts the response body rather than
/// letting a truncation pass for a complete response.
pub struct ForwardExchange<E>
where
    E: UpstreamExchange,
{
    head: InferenceResponseHead,
    live: Option<Live<E>>,
    preloaded: Option<Vec<u8>>,
    facts: UsageFacts,
    clock: ClockFn,
    ids: IdGenFn,
    sink: UsageSink,
    ops: std::sync::Arc<OpsCounters>,
}

/// Upstream-side state that exists only until the stream terminates.
struct Live<E> {
    upstream: E,
    first_chunk: Option<Vec<u8>>,
    shadow: MeterShadow,
    response_capture: Option<Vec<u8>>,
}

impl<E> ForwardExchange<E>
where
    E: UpstreamExchange,
{
    /// Creates one exchange over an established upstream stream.
    #[allow(
        clippy::too_many_arguments,
        reason = "exchange-scoped facts travel together once"
    )]
    pub(crate) fn new(
        head: InferenceResponseHead,
        upstream: E,
        first_chunk: Option<Vec<u8>>,
        is_sse: bool,
        capture_response: bool,
        facts: UsageFacts,
        clock: ClockFn,
        ids: IdGenFn,
        sink: UsageSink,
        ops: std::sync::Arc<OpsCounters>,
    ) -> Self {
        let shadow = MeterShadow::new(
            is_sse,
            facts.protocol,
            facts.request_model.as_deref(),
            facts.usage_extension.clone(),
        );
        let response_capture = capture_response.then(Vec::new);
        Self {
            head,
            live: Some(Live {
                upstream,
                first_chunk,
                shadow,
                response_capture,
            }),
            preloaded: None,
            facts,
            clock,
            ids,
            sink,
            ops,
        }
    }

    /// Creates a terminal exchange over one preloaded body chunk and no
    /// upstream stream, used for synthesized failure responses. Usage
    /// finalization already happened eagerly, so this exchange never
    /// finalizes: `live` starts empty.
    #[allow(
        clippy::too_many_arguments,
        reason = "symmetric with the live constructor"
    )]
    pub(crate) fn preloaded(
        head: InferenceResponseHead,
        body: Vec<u8>,
        facts: UsageFacts,
        clock: ClockFn,
        ids: IdGenFn,
        sink: UsageSink,
        ops: std::sync::Arc<OpsCounters>,
    ) -> Self {
        Self {
            head,
            live: None,
            preloaded: Some(body),
            facts,
            clock,
            ids,
            sink,
            ops,
        }
    }

    /// Finalizes exactly once, taking the live state out so the upstream
    /// exchange drops (or is cancelled) at most once as well.
    ///
    /// The shadow flushes for every terminal status, not just completion:
    /// trailing usage bytes observed before a cancel, failure, or downstream
    /// disconnect still count toward the final record
    /// (docs/specs/core/04-metering.md incomplete-record rules).
    fn finalize_once(&mut self, status: UsageStatus) {
        let Some(mut live) = self.live.take() else {
            return;
        };
        live.shadow.finish();
        let observation = live.shadow.observation();
        let response_body = live
            .response_capture
            .take()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let effective_status = if status == UsageStatus::Completed
            && (self.head.status() >= 400
                || (observation.is_none()
                    && response_body.as_deref().is_some_and(response_carries_error)))
        {
            UsageStatus::Failed
        } else {
            status
        };
        finalize(
            &self.facts,
            observation,
            response_body,
            effective_status,
            &self.clock,
            &self.ids,
            &self.sink,
            &self.ops,
        );
        drop(live);
    }
}

fn response_carries_error(body: &str) -> bool {
    let trimmed = body.trim();
    if trimmed.starts_with('{')
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
    {
        return map.get("error").is_some_and(|v| !v.is_null());
    }
    trimmed
        .lines()
        .any(|line| line.trim() == "event: error" || line.trim().starts_with("event:error"))
}

impl<E> InferenceExchange for ForwardExchange<E>
where
    E: UpstreamExchange + Send,
{
    fn head(&self) -> &InferenceResponseHead {
        &self.head
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError> {
        if self.live.is_none() {
            return Ok(self.preloaded.take());
        }
        let Some(live) = self.live.as_mut() else {
            return Ok(None);
        };
        let chunk = match live.first_chunk.take() {
            Some(chunk) => Some(chunk),
            None => match live.upstream.next_chunk().await {
                Ok(chunk) => chunk,
                Err(error) => {
                    tracing::debug!(code = error.code(), "upstream stream failed mid-exchange");
                    self.finalize_once(UsageStatus::Failed);
                    return Err(ProxyError::new(
                        ocp_edge_api::ErrorCode::UpstreamUnreachableError,
                        "upstream stream failed mid-exchange",
                    ));
                }
            },
        };
        let Some(chunk) = chunk else {
            self.finalize_once(UsageStatus::Completed);
            return Ok(None);
        };
        if self.facts.first_byte_ms.is_none() {
            let elapsed = (self.clock)().saturating_sub(self.facts.started_at_unix_ms);
            self.facts.first_byte_ms = Some(elapsed);
        }
        if let Some(live) = self.live.as_mut() {
            live.shadow.accept(&chunk);
            if let Some(buf) = live.response_capture.as_mut() {
                buf.extend_from_slice(&chunk);
            }
        }
        Ok(Some(chunk))
    }

    async fn cancel(mut self) -> Result<(), ProxyError> {
        if let Some(mut live) = self.live.take() {
            // Trailing shadow bytes complete before the incomplete record is
            // built: usage observed up to cancellation is never lost.
            live.shadow.finish();
            let response_body = live
                .response_capture
                .take()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            finalize(
                &self.facts,
                live.shadow.observation(),
                response_body,
                UsageStatus::Incomplete,
                &self.clock,
                &self.ids,
                &self.sink,
                &self.ops,
            );
            // Graceful cancellation: the adapter drops its response body,
            // aborting the connection read.
            if let Err(error) = live.upstream.cancel().await {
                tracing::debug!(code = error.code(), "upstream cancel reported an error");
            }
        }
        Ok(())
    }
}

impl<E> Drop for ForwardExchange<E>
where
    E: UpstreamExchange,
{
    fn drop(&mut self) {
        // Abandoned without cancel: downstream disconnected mid-stream. The
        // upstream exchange drops with `live`, aborting the connection; the
        // incomplete record still reaches the synchronous sink.
        self.finalize_once(UsageStatus::Incomplete);
    }
}
