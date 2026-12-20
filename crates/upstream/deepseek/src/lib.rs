// roadmap: RM-A6
//! DeepSeek upstream adapter — the second reference implementation of the
//! provider boundary in `docs/architecture/07-provider-plugging.md`.
//!
//! Wire facts come from `docs/specs/providers/02-deepseek.md`: v1-less
//! endpoint paths, bearer auth on every family, no session concept, no quota
//! meters, no cost reporting. Cost is computed from a configured price list
//! with exact decimal arithmetic in [`usage_ext`].

mod client;
mod decimal;
mod error;
mod exchange;
mod price;
mod priced;
mod usage_ext;
mod wire;

pub use client::{DeepSeekClient, DeepSeekConfig, DeepSeekConfigError};
pub use exchange::DeepSeekExchange;
pub use price::PriceList;
pub use usage_ext::DeepSeekUsageExtension;

#[cfg(test)]
mod tests;

pub mod config;
