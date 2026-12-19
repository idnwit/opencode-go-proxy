//! The failover loop of docs/specs/core/02-key-pool.md and the terminal
//! outcomes of a request that no key could serve.

use std::collections::HashMap;

use ocp_edge_api::{ErrorCode, InferenceRequest, InferenceResponseHead, ProxyError};
use ocp_kernel_keypool::{FailureKind, KeySelection, MAX_FAILOVER_ATTEMPTS};
use ocp_kernel_metering::UsageStatus;
use ocp_upstream_contract::{UpstreamClient, UpstreamCredential, UpstreamResponseHead};

use crate::attempt::Probe;
use crate::service::{UsageFactsSeed, downstream_headers, is_sse, pool_exhausted};
use crate::upstream_req::build_upstream_request;
use crate::usage::{UsageFacts, finalize};
use crate::{ForwardExchange, service::Forwarder};
use std::sync::Arc;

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
        let now_secs = seed.started_at_unix_ms / 1000;
        let policy = self.meter_policy_for_model(seed.request_model.as_deref());
        let mut selection = self.select_key(&seed.session_id, policy, now_secs)?;
        let mut rewrite = self.rewrite();
        // Whether any upstream open was attempted. Metering consequence per
        // docs/specs/core/04-metering.md: a terminal failure after upstream
        // contact still yields one `failed` usage record; pool exhaustion
        // before any contact (or a key missing from storage) yields none,
        // because nothing meterable ever reached a provider.
        let mut upstream_contacted = false;
        for attempt in 1..=MAX_FAILOVER_ATTEMPTS {
            let final_attempt = attempt == MAX_FAILOVER_ATTEMPTS;
            // A pool key missing from storage is a local configuration race
            // that never reaches upstream; it is excluded from ops error
            // counting because nothing about key quality was observed.
            let mut storage_race = false;
            let outcome = match secrets.get(selection.key_id().as_str()) {
                Some(secret) => {
                    let upstream_request = build_upstream_request(
                        request,
                        &mut rewrite,
                        seed.session_id.as_str(),
                        secret,
                    )?;
                    let credential = UpstreamCredential::new(secret.clone());
                    upstream_contacted = true;
                    crate::attempt::probe(
                        &self.upstream,
                        upstream_request,
                        &credential,
                        !final_attempt,
                    )
                    .await
                }
                // A pool key missing from storage is a configuration race;
                // treat it as network-class so other keys serve the session.
                None => {
                    storage_race = true;
                    Probe::Retryable(FailureKind::Network)
                }
            };
            match outcome {
                Probe::Live(head, exchange, first_chunk) => {
                    // docs/specs/core/04-metering.md rule 2: a live error
                    // status is the terminal error of this key — failover
                    // statuses reach this branch only on the final attempt,
                    // other 4xx pass through on any attempt.
                    if let Some(class) = crate::ops::ErrorClass::from_live_status(head.status()) {
                        self.ops.record_error(
                            selection.key_id().as_str(),
                            class,
                            seed.request_model.as_deref(),
                        );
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
                        self.finalize_facts(seed, selection.key_id().clone(), request.body());
                    facts.first_byte_ms = first_byte_ms;
                    return Ok(self.establish(head, exchange, first_chunk, facts));
                }
                Probe::Retryable(kind) => {
                    tracing::info!(?kind, attempt, "upstream attempt failed before first byte");
                    // docs/specs/core/04-metering.md rule 3: the attempt error
                    // counts against this key even though no usage record
                    // ever exists for the failed attempt.
                    if !storage_race {
                        self.ops.record_error(
                            selection.key_id().as_str(),
                            crate::ops::ErrorClass::from_failure_kind(kind),
                            seed.request_model.as_deref(),
                        );
                    }
                    if final_attempt {
                        return self.terminal_failure(
                            kind,
                            seed,
                            &selection,
                            upstream_contacted,
                            request.body(),
                        );
                    }
                    match self.failover(&seed.session_id, &selection, kind, policy, now_secs) {
                        Some(next) => {
                            if !storage_race
                                && let Some(reason) =
                                    crate::ops::FailoverReason::from_failure_kind(kind)
                            {
                                self.ops
                                    .record_failover(selection.key_id().as_str(), reason);
                            }
                            selection = next
                        }
                        // No further key is eligible: the last failure becomes
                        // the terminal outcome per failover rule 4.
                        None => {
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
                Probe::FinalFailure(kind) => {
                    self.ops.record_error(
                        selection.key_id().as_str(),
                        crate::ops::ErrorClass::from_failure_kind(kind),
                        seed.request_model.as_deref(),
                    );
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
