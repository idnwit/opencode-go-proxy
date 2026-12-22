# Edge API

Downstream endpoint, streaming, caller-validation, usage-report, and error contracts.

## Quick start

Implement [`InferenceHandler`] at a service boundary. Besides opening exchanges, implementations explicitly validate catalog access so strict alias-only discovery never becomes an unauthenticated side channel.

[`ValidatePort`] authenticates one caller and checks quota; every adapter fails closed. [`UsageSink`] receives one record per terminated exchange and never blocks forwarding.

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

    async fn validate_catalog_access(&self, _: &str) -> Result<(), ProxyError> {
        Ok(())
    }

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
- the catalog default validates access before returning an empty list
- RFC 7230 §6.1 static hop-by-hop names and `Connection`-nominated headers
  strip; end-to-end headers do not
- the legacy `Proxy-Connection` header strips as hop-by-hop
