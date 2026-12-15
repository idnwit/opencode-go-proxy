# Upstream contract

Provider-neutral upstream streaming, catalog, and meter ports.

## Quick start

Implement [`UpstreamClient`] and [`UpstreamExchange`] for a provider adapter. The public interface is a typed skeleton in this revision; behavior is intentionally unimplemented.

## Mock implementation

A canned client that answers every exchange with a fixed 200 head and replays preloaded byte chunks in order; catalog and usage return fixed empty values.

```rust
use std::collections::VecDeque;

use ocp_upstream_contract::{
    ModelCatalog, UpstreamClient, UpstreamCredential, UpstreamError, UpstreamExchange,
    UpstreamRequest, UpstreamResponseHead, UpstreamUsage,
};

/// An exchange replaying canned body chunks in order, then ending the stream.
pub struct CannedExchange {
    chunks: VecDeque<Vec<u8>>,
}

impl UpstreamExchange for CannedExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        Ok(self.chunks.pop_front())
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        Ok(())
    }
}

/// A client returning a fixed 200 head and canned chunks for every request.
pub struct CannedClient {
    chunks: Vec<Vec<u8>>,
}

impl UpstreamClient for CannedClient {
    type Exchange = CannedExchange;

    async fn open_exchange(
        &self,
        _request: UpstreamRequest,
        _credential: &UpstreamCredential,
    ) -> Result<(UpstreamResponseHead, Self::Exchange), UpstreamError> {
        let head = UpstreamResponseHead::new(200, vec![]);
        let exchange = CannedExchange {
            chunks: self.chunks.iter().cloned().collect(),
        };
        Ok((head, exchange))
    }

    async fn model_catalog(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<ModelCatalog, UpstreamError> {
        Ok(ModelCatalog::from_bytes(b"{}".to_vec()))
    }

    async fn usage(
        &self,
        _credential: &UpstreamCredential,
    ) -> Result<UpstreamUsage, UpstreamError> {
        Ok(UpstreamUsage::new(None, None, None))
    }
}
```
