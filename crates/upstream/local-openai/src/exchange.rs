// roadmap: RM-B4
//! Live response exchanges: native pass-through bytes or incremental
//! translated downstream protocol bytes.

use std::collections::VecDeque;

use ocp_pipeline_translate::ChatStreamTranslator;
use ocp_upstream_contract::{UpstreamError, UpstreamExchange};

use crate::error::classify_transport_error;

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

/// The raw response stream over one upstream HTTP response.
pub struct RawExchange {
    response: Option<reqwest::Response>,
    finished: bool,
}

impl RawExchange {
    pub(crate) fn new(response: reqwest::Response) -> Self {
        Self {
            response: Some(response),
            finished: false,
        }
    }

    async fn next_raw_chunk(&mut self) -> Result<Option<Vec<u8>>, UpstreamError> {
        if self.finished {
            return Ok(None);
        }
        let Some(response) = self.response.as_mut() else {
            self.finished = true;
            return Ok(None);
        };
        match response.chunk().await {
            Ok(Some(bytes)) => Ok(Some(bytes.to_vec())),
            Ok(None) => {
                self.finished = true;
                self.response = None;
                Ok(None)
            }
            Err(error) => {
                self.finished = true;
                self.response = None;
                Err(classify_transport_error(&error))
            }
        }
    }

    async fn cancel_raw(mut self) -> Result<(), UpstreamError> {
        self.response = None;
        self.finished = true;
        Ok(())
    }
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
            Self::Raw(raw) => raw.next_raw_chunk().await,
            Self::Canned(body) => Ok(body.take()),
            Self::Translating(exchange) => exchange.next_translated_chunk().await,
        }
    }

    async fn cancel(self) -> Result<(), UpstreamError> {
        match self {
            Self::Raw(raw) => raw.cancel_raw().await,
            Self::Translating(exchange) => exchange.raw.cancel_raw().await,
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
            match self.raw.next_raw_chunk().await {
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
