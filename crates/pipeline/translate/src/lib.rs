#![doc = include_str!("../README.md")]
#![forbid(unsafe_code)]

mod error;
mod request;
mod request_anthropic;
mod request_responses;
mod response;
mod stream;
mod stream_anthropic;
mod stream_responses;

pub use error::TranslateError;
pub use request::request_to_chat_completions;
pub use response::{chat_error_to_protocol, chat_response_to_protocol};
pub use stream::ChatStreamTranslator;

#[cfg(test)]
mod tests;
