#![doc = include_str!("../README.md")]

use ocp_edge_api::{
    InferenceExchange, InferenceHandler, InferenceRequest, InferenceResponseHead, ProxyError,
};
use ocp_pipeline_transforms::EgressMetering;
use ocp_storage_contract::{AccountStore, KeyPoolStore, QuotaStore, UsageStore};
use ocp_upstream_contract::{UpstreamClient, UpstreamExchange};

/// Inference forwarding service wired with provider and storage ports.
pub struct Forwarder<U, S>
where
    U: UpstreamClient,
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    upstream: U,
    storage: S,
}

impl<U, S> Forwarder<U, S>
where
    U: UpstreamClient,
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    /// Creates the forwarding service from ports selected by the composition root.
    pub fn new(upstream: U, storage: S) -> Self {
        Self { upstream, storage }
    }

    /// Returns the upstream port.
    pub fn upstream(&self) -> &U {
        &self.upstream
    }

    /// Returns the storage port implementation.
    pub fn storage(&self) -> &S {
        &self.storage
    }
}

/// One live forwarding exchange.
pub struct ForwardExchange<E>
where
    E: UpstreamExchange,
{
    head: InferenceResponseHead,
    upstream: E,
    metering: EgressMetering,
}

impl<E> ForwardExchange<E>
where
    E: UpstreamExchange,
{
    /// Creates an exchange shell from already established response metadata.
    pub fn new(head: InferenceResponseHead, upstream: E, metering: EgressMetering) -> Self {
        Self {
            head,
            upstream,
            metering,
        }
    }

    /// Returns the upstream exchange.
    pub fn upstream(&self) -> &E {
        &self.upstream
    }

    /// Returns the per-stream metering transform.
    pub fn metering(&self) -> &EgressMetering {
        &self.metering
    }
}

impl<E> InferenceExchange for ForwardExchange<E>
where
    E: UpstreamExchange,
{
    fn head(&self) -> &InferenceResponseHead {
        &self.head
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError> {
        todo!()
    }

    async fn cancel(self) -> Result<(), ProxyError> {
        todo!()
    }
}

impl<U, S> InferenceHandler for Forwarder<U, S>
where
    U: UpstreamClient,
    S: AccountStore + UsageStore + QuotaStore + KeyPoolStore,
{
    type Exchange = ForwardExchange<U::Exchange>;

    async fn open(&self, request: InferenceRequest) -> Result<Self::Exchange, ProxyError> {
        let _ = request;
        todo!()
    }
}
