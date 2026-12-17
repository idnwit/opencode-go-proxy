# Edge API

Downstream endpoint, streaming-handler, and error contracts.

## Quick start

Implement [`InferenceHandler`] at a service boundary. The public interface is a typed skeleton in this revision; behavior is intentionally unimplemented on the contract side.

## Mock implementation

A canned inference handler accepting every request with a fixed empty 200 stream.

```rust
use std::collections::VecDeque;

use ocp_edge_api::{
    InferenceExchange, InferenceHandler, InferenceRequest, InferenceResponseHead, ProxyError,
};

/// An exchange with a fixed head replaying canned downstream chunks in order.
pub struct CannedExchange {
    head: InferenceResponseHead,
    chunks: VecDeque<Vec<u8>>,
}

impl InferenceExchange for CannedExchange {
    fn head(&self) -> &InferenceResponseHead {
        &self.head
    }

    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, ProxyError> {
        Ok(self.chunks.pop_front())
    }

    async fn cancel(self) -> Result<(), ProxyError> {
        Ok(())
    }
}

/// A handler accepting every inference request with a fixed empty 200 stream.
pub struct AcceptAll;

impl InferenceHandler for AcceptAll {
    type Exchange = CannedExchange;

    async fn open(&self, _request: InferenceRequest) -> Result<Self::Exchange, ProxyError> {
        Ok(CannedExchange {
            head: InferenceResponseHead::new(200, vec![]),
            chunks: VecDeque::new(),
        })
    }
}
```

## Tested behaviors

- CRLF and control bytes in header names or values reject at request
  construction with `ValidationError`
- control bytes in the inference path reject at construction
- ordinary token-shaped headers pass validation
- RFC 7230 §6.1 static hop-by-hop names and `Connection`-nominated headers
  strip; end-to-end headers do not
