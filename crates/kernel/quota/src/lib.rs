#![doc = include_str!("../README.md")]

mod compose;
mod enforce;
mod error;
mod model;
mod month;

pub use compose::{VirtualQuota, virtual_quota};
pub use enforce::{QuotaDecision, QuotaExhaustion, QuotaPeriod, UsageTotals, enforce};
pub use error::QuotaError;
pub use model::{Dimension, ModelId, QuotaBound, QuotaPolicy};
