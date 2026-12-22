//! The failover loop of docs/specs/core/02-key-pool.md and the terminal
//! outcomes of a request that no key could serve.

use std::collections::HashMap;

use ocp_edge_api::{ErrorCode, InferenceRequest, InferenceResponseHead, ProxyError};
use ocp_kernel_keypool::{FailureKind, KeySelection, MAX_FAILOVER_ATTEMPTS, MeterPolicy};
use ocp_kernel_metering::UsageStatus;
use ocp_pipeline_transforms::IngressRewrite;
use ocp_upstream_contract::{UpstreamClient, UpstreamCredential, UpstreamResponseHead};

use crate::attempt::Probe;
use crate::service::{UsageFactsSeed, downstream_headers, is_sse, pool_exhausted};
use crate::upstream_req::build_upstream_request;
use crate::usage::{UsageFacts, finalize};
use crate::{ForwardExchange, service::Forwarder};
use std::sync::Arc;

/// Immutable per-request inputs shared by every failover attempt.
struct FailoverInputs<'a> {
    request: &'a InferenceRequest,
    seed: &'a UsageFactsSeed,
    secrets: &'a HashMap<String, String>,
    policy: MeterPolicy,
}

/// The probe of one candidate key, flagging whether the failure stems from
/// the local key-material storage race rather than any upstream observation.
struct CandidateProbe<E> {
    outcome: Probe<E>,
    storage_race: bool,
}

/// The loop continuation after one retryable failure.
enum RetryStep<E: ocp_upstream_contract::UpstreamExchange> {
    /// Failover selected the next candidate key.
    Failover(KeySelection),
    /// The request settled: either the terminal error or a synthesized
    /// terminal failure exchange. Boxed: the failover continuation is the
    /// hot path and must stay small.
    Terminal(Box<Result<ForwardExchange<E>, ProxyError>>),
}

impl<U, V, K> Forwarder<U, V, K>
where
    U: UpstreamClient,
    V: crate::validate::ValidatePort,
    K: crate::material::KeyMaterialPort,
{
    /// Runs the failover loop of docs/specs/core/02-key-pool.md: at most
    /// `MAX_FAILOVER_ATTEMPTS` keys are tried, all before the first downstream
    /// byte.
    pub(crate) async fn open_with_failover(
        &self,
        request: &InferenceRequest,
        seed: &UsageFactsSeed,
        secrets: &HashMap<String, String>,
    ) -> Result<ForwardExchange<U::Exchange>, ProxyError> {
        let policy = self.meter_policy_for_model(seed.request_model.as_deref());
        let started_secs = seed.started_at_unix_ms / 1000;
        let mut selection = self.select_key(&seed.session_id, policy, started_secs)?;
        let mut rewrite = self.rewrite();
        // Whether any upstream open was attempted. Metering consequence per
        // docs/specs/core/04-metering.md: a terminal failure after upstream
        // contact still yields one `failed` usage record; pool exhaustion
        // before any contact (or a key missing from storage) yields none,
        // because nothing meterable ever reached a provider.
        let mut upstream_contacted = false;
        let inputs = FailoverInputs {
            request,
            seed,
            secrets,
            policy,
        };
        for attempt in 1..=MAX_FAILOVER_ATTEMPTS {
            let final_attempt = attempt == MAX_FAILOVER_ATTEMPTS;
            let probe = self
                .probe_candidate(
                    &inputs,
                    &mut rewrite,
                    &selection,
                    final_attempt,
                    &mut upstream_contacted,
                )
                .await?;
            match probe.outcome {
                Probe::Live(head, exchange, first_chunk) => {
                    return Ok(self.live_outcome(head, exchange, first_chunk, &inputs, &selection));
                }
                Probe::Retryable(kind) => {
                    tracing::info!(?kind, attempt, "upstream attempt failed before first byte");
                    match self.retry_step(
                        kind,
                        probe.storage_race,
                        final_attempt,
                        &inputs,
                        &selection,
                        upstream_contacted,
                    ) {
                        RetryStep::Failover(next) => selection = next,
                        RetryStep::Terminal(result) => return *result,
                    }
                }
                Probe::FinalFailure(kind) => {
                    self.ops.record_error(
                        selection.key_id().as_str(),
                        crate::ops::ErrorClass::from_failure_kind(kind),
                        seed.request_model.as_deref(),
                    );
                    self.record_final_failure(&inputs, &selection, kind);
                    return self.terminal_failure(
                        kind,
                        seed,
                        &selection,
                        upstream_contacted,
                        request.body(),
                    );
                }
            }
        }
        Err(pool_exhausted())
    }

    /// Executes one failover candidate: builds the upstream request for the
    /// selected key and probes it, or synthesizes a network-class retryable
    /// probe when the key is missing from storage.
    ///
    /// A pool key missing from storage is a local configuration race that
    /// never reaches upstream; it is excluded from ops error counting because
    /// nothing about key quality was observed. Any real probe marks upstream
    /// as contacted for the metering consequence documented on the loop.
    async fn probe_candidate(
        &self,
        inputs: &FailoverInputs<'_>,
        rewrite: &mut IngressRewrite,
        selection: &KeySelection,
        final_attempt: bool,
        upstream_contacted: &mut bool,
    ) -> Result<CandidateProbe<U::Exchange>, ProxyError> {
        let Some(secret) = inputs.secrets.get(selection.key_id().as_str()) else {
            return Ok(CandidateProbe {
                outcome: Probe::Retryable(FailureKind::Network),
                storage_race: true,
            });
        };
        let upstream_request = build_upstream_request(
            inputs.request,
            rewrite,
            inputs.seed.session_id.as_str(),
            secret,
        )?;
        let credential = UpstreamCredential::new(secret.clone());
        *upstream_contacted = true;
        let outcome = crate::attempt::probe(
            &self.upstream,
            upstream_request,
            &credential,
            !final_attempt,
        )
        .await;
        Ok(CandidateProbe {
            outcome,
            storage_race: false,
        })
    }

    /// Handles a live probe: records ops observations and builds the
    /// downstream exchange.
    ///
    /// docs/specs/core/04-metering.md rule 2: a live error status is the
    /// terminal error of this key — failover statuses reach this branch only
    /// on the final attempt, other 4xx pass through on any attempt.
    fn live_outcome(
        &self,
        head: UpstreamResponseHead,
        exchange: U::Exchange,
        first_chunk: Option<Vec<u8>>,
        inputs: &FailoverInputs<'_>,
        selection: &KeySelection,
    ) -> ForwardExchange<U::Exchange> {
        let seed = inputs.seed;
        if let Some(class) = crate::ops::ErrorClass::from_live_status(head.status()) {
            self.ops.record_error(
                selection.key_id().as_str(),
                class,
                seed.request_model.as_deref(),
            );
        }
        if let Some(kind) = crate::attempt::failover_status(head.status()) {
            self.record_final_failure(inputs, selection, kind);
        }
        let first_byte_ms = first_chunk
            .as_ref()
            .map(|_| (self.clock)().saturating_sub(seed.started_at_unix_ms));
        if let Some(ttft) = first_byte_ms
            && head.status() < 400
        {
            let model = seed.request_model.as_deref().unwrap_or("unknown");
            self.ops
                .record_ttft(selection.key_id().as_str(), model, ttft);
        }
        let mut facts =
            self.finalize_facts(seed, selection.key_id().clone(), inputs.request.body());
        facts.first_byte_ms = first_byte_ms;
        self.establish(head, exchange, first_chunk, facts)
    }

    /// Handles a retryable failure: records the attempt error, then either
    /// selects the next failover candidate or settles the terminal outcome.
    ///
    /// docs/specs/core/04-metering.md rule 3: the attempt error counts
    /// against this key even though no usage record ever exists for the
    /// failed attempt. When no further key is eligible the last failure
    /// becomes the terminal outcome per failover rule 4.
    fn retry_step(
        &self,
        kind: FailureKind,
        storage_race: bool,
        final_attempt: bool,
        inputs: &FailoverInputs<'_>,
        selection: &KeySelection,
        upstream_contacted: bool,
    ) -> RetryStep<U::Exchange> {
        let seed = inputs.seed;
        if !storage_race {
            self.ops.record_error(
                selection.key_id().as_str(),
                crate::ops::ErrorClass::from_failure_kind(kind),
                seed.request_model.as_deref(),
            );
        }
        let terminal = |forwarder: &Self, selection: &KeySelection| {
            forwarder.terminal_failure(
                kind,
                seed,
                selection,
                upstream_contacted,
                inputs.request.body(),
            )
        };
        if final_attempt {
            // A storage race observed nothing about the key, so only a real
            // upstream failure feeds its health.
            if !storage_race {
                self.record_final_failure(inputs, selection, kind);
            }
            return RetryStep::Terminal(Box::new(terminal(self, selection)));
        }
        let Some(next) = self.failover(&seed.session_id, selection, kind, inputs.policy) else {
            return RetryStep::Terminal(Box::new(terminal(self, selection)));
        };
        if !storage_race && let Some(reason) = crate::ops::FailoverReason::from_failure_kind(kind) {
            self.ops
                .record_failover(selection.key_id().as_str(), reason);
        }
        RetryStep::Failover(next)
    }

    /// Feeds the failure of the last permitted attempt into the key pool.
    ///
    /// docs/specs/core/02-key-pool.md key states and failover rules 3 and 5
    /// hold on every attempt: the key cools down or disables and the session
    /// leaves it. The attempt cap is spent, so the replacement key only
    /// serves the session's next request.
    fn record_final_failure(
        &self,
        inputs: &FailoverInputs<'_>,
        selection: &KeySelection,
        kind: FailureKind,
    ) {
        let _next_request_key =
            self.failover(&inputs.seed.session_id, selection, kind, inputs.policy);
    }

    /// Builds the downstream-facing direct-pull exchange over one established
    /// upstream stream.
    fn establish(
        &self,
        head: UpstreamResponseHead,
        exchange: U::Exchange,
        first_chunk: Option<Vec<u8>>,
        facts: UsageFacts,
    ) -> ForwardExchange<U::Exchange> {
        let sse = is_sse(&head);
        let capture_response = facts.request_body.is_some();
        let downstream_head = InferenceResponseHead::new(head.status(), downstream_headers(&head));
        ForwardExchange::new(
            downstream_head,
            exchange,
            first_chunk,
            sse,
            capture_response,
            facts,
            Arc::clone(&self.clock),
            Arc::clone(&self.ids),
            Arc::clone(&self.sink),
            Arc::clone(&self.ops),
        )
    }

    /// The terminal outcome of a request that failed on every key it could
    /// try: network failure everywhere is the explicit
    /// `UpstreamUnreachableError` of the downstream spec; every other class is
    /// a synthesized status-mirroring response (see `attempt.rs` docs). The
    /// failed request still yields exactly one usage record, flagged `failed`
    /// per docs/specs/core/04-metering.md.
    fn terminal_failure(
        &self,
        kind: FailureKind,
        seed: &UsageFactsSeed,
        selection: &KeySelection,
        upstream_contacted: bool,
        request_body: &[u8],
    ) -> Result<ForwardExchange<U::Exchange>, ProxyError> {
        if kind == FailureKind::Network {
            // Every key failed pre-first-byte with a network-class error.
            // When upstream was actually contacted the request is meterable
            // work that failed: emit exactly one `failed` record even though
            // no exchange ever exists. When the pool was exhausted before
            // any contact — or keys were missing from storage — nothing
            // reached a provider and no record is emitted. `TBD:` whether
            // per-attempt granularity is worth recording once the metering
            // spec addresses attempt-level detail.
            if upstream_contacted {
                let facts = self.finalize_facts(seed, selection.key_id().clone(), request_body);
                finalize(
                    &facts,
                    None,
                    None,
                    UsageStatus::Failed,
                    &self.clock,
                    &self.ids,
                    &self.sink,
                    &self.ops,
                );
            }
            return Err(ProxyError::new(
                ErrorCode::UpstreamUnreachableError,
                "network failure on every attempted key",
            ));
        }
        let facts = self.finalize_facts(seed, selection.key_id().clone(), request_body);
        Ok(self.synthesize_failure(kind, facts))
    }

    /// Synthesizes the terminal failure response for attempts whose error
    /// bodies the upstream adapter consumed; see `attempt.rs` module docs.
    fn synthesize_failure(
        &self,
        kind: FailureKind,
        facts: UsageFacts,
    ) -> ForwardExchange<U::Exchange> {
        let status = crate::attempt::synthesized_failure_status(kind);
        let body = crate::attempt::synthesized_failure_body(kind);
        let response_body = facts
            .request_body
            .is_some()
            .then(|| String::from_utf8_lossy(&body).into_owned());
        finalize(
            &facts,
            None,
            response_body,
            UsageStatus::Failed,
            &self.clock,
            &self.ids,
            &self.sink,
            &self.ops,
        );
        // The body is a JSON error envelope; the head must say so or
        // downstream clients cannot content-match the failure shape.
        let head = InferenceResponseHead::new(
            status,
            vec![ocp_edge_api::DownstreamHeader::new(
                "content-type".to_owned(),
                "application/json".to_owned(),
            )],
        );
        ForwardExchange::preloaded(
            head,
            body,
            facts,
            Arc::clone(&self.clock),
            Arc::clone(&self.ids),
            Arc::clone(&self.sink),
            Arc::clone(&self.ops),
        )
    }
}
