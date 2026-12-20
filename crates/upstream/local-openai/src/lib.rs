// roadmap: RM-B4
//! Local OpenAI-compatible upstream adapter implementing
//! `docs/specs/providers/03-local-openai.md`.
//!
//! The upstream natively serves Chat Completions only. Responses and
//! Anthropic downstream families are provider-adapter translations through
//! `ocp-pipeline-translate`; core routing and metering stay provider-neutral.

mod client;
mod error;
mod exchange;
mod usage_ext;
mod wire;

pub mod config;

pub use client::{LocalOpenAiClient, LocalOpenAiConfig, LocalOpenAiConfigError};
pub use exchange::LocalOpenAiExchange;
pub use usage_ext::LocalOpenAiUsageExtension;

#[cfg(test)]
mod tests;
