// roadmap: RM-B4
//! Live response exchanges: native pass-through bytes or incremental
//! translated downstream protocol bytes.

use std::collections::VecDeque;

use ocp_pipeline_translate::ChatStreamTranslator;
use ocp_upstream_contract::{UpstreamError, UpstreamExchange};
use ocp_upstream_http::RawExchange;

/// One live local-openai response body stream.
pub enum LocalOpenAiExchange {
    /// Native Chat Completions bytes pass through untouched.
    Raw(RawExchange),
    /// Chat Completions bytes translate incrementally into the requested
    /// downstream protocol family.
    Translating(Box<TranslatingExchange>),
    /// A provider-boundary synthesized response body, used when request
    /// translation rejects before any upstream connection opens.
    Canned(Option<Vec<u8>>),
}

/// Incremental translation wrapper. Because one upstream chunk can expand
/// into several downstream lifecycle events, emitted bytes queue internally;
/// the queue is bounded by the fixed small event expansion of one input chunk.
pub struct TranslatingExchange {
    raw: RawExchange,
    translator: ChatStreamTranslator,
    pending: VecDeque<Vec<u8>>,
    finished: bool,
}

impl TranslatingExchange {
    pub(crate) fn new(response: reqwest::Response, translator: ChatStreamTranslator) -> Self {
        Self {
            raw: RawExchange::new(response),
            translator,
            pending: VecDeque::new(),
            finished: false,
        }
    }
}

impl UpstreamExchange for LocalOpenAiExchange {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        match self {
            Self::Raw(raw) => raw.next_chunk().await,
            Self::Canned(body) => Ok(body.take()),
            Self::Translating(exchange) => exchange.next_translated_chunk().await,
        }
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        match self {
            Self::Raw(raw) => raw.cancel().await,
            Self::Translating(exchange) => exchange.raw.cancel().await,
            Self::Canned(_) => Ok(()),
        }
    }
}

impl TranslatingExchange {
    async fn next_translated_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        loop {
            if let Some(chunk) = self.pending.pop_front() {
                return Ok(Some(chunk));
            }
            if self.finished {
                return Ok(None);
            }
            match self.raw.next_chunk().await {
                Ok(Some(bytes)) => {
                    let emitted = self
                        .translator
                        .accept(&bytes)
                        .map_err(|_| UpstreamError::MalformedResponse)?;
                    self.pending.extend(emitted);
                }
                Ok(None) => {
                    self.finished = true;
                    let emitted = self
                        .translator
                        .finish()
                        .map_err(|_| UpstreamError::MalformedResponse)?;
                    self.pending.extend(emitted);
                }
                Err(error) => return Err(error),
            }
        }
    }
}
