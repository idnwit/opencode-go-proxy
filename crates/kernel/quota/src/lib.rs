#![doc = include_str!("../README.md")]

use std::collections::BTreeMap;

/// An exact upstream model identifier.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ModelId {
    value: String,
}

impl ModelId {
    /// Creates a validated exact model identifier.
    pub fn new(value: impl Into<String>) -> Result<Self, QuotaError> {
        let _ = value;
        todo!()
    }

    /// Returns the exact model id.
    pub fn as_str(&self) -> &str {
        &self.value
    }
}

/// One quota dimension measured over a UTC calendar month.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Dimension {
    /// All input and output tokens across all models.
    TokensTotal,
    /// All input and output tokens for one exact model.
    TokensModel(ModelId),
    /// Estimated cost in micro-USD across all models.
    CostTotal,
    /// Estimated cost in micro-USD for one exact model.
    CostModel(ModelId),
}

/// The bound one policy source contributes for a dimension.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QuotaBound {
    /// This source makes the dimension unlimited.
    Unlimited,
    /// This source contributes a finite amount.
    Finite(u64),
}

/// A multi-dimensional quota policy owned by one allocation source.
pub struct QuotaPolicy {
    dimensions: BTreeMap<Dimension, QuotaBound>,
}

impl QuotaPolicy {
    /// Creates a policy with no dimensions.
    pub fn empty() -> Self {
        Self {
            dimensions: BTreeMap::new(),
        }
    }

    /// Creates a policy from validated dimension entries.
    pub fn from_dimensions(dimensions: BTreeMap<Dimension, QuotaBound>) -> Self {
        Self { dimensions }
    }

    /// Returns the contribution for one dimension when the policy carries it.
    pub fn get(&self, dimension: &Dimension) -> Option<QuotaBound> {
        self.dimensions.get(dimension).copied()
    }

    /// Iterates over dimension contributions in deterministic order.
    pub fn iter(&self) -> impl Iterator<Item = (&Dimension, &QuotaBound)> {
        self.dimensions.iter()
    }
}

/// The derived dimension-wise sum of all quota sources for one member.
pub struct VirtualQuota {
    dimensions: BTreeMap<Dimension, QuotaBound>,
}

impl VirtualQuota {
    /// Creates a virtual quota from composed dimension entries.
    pub fn from_dimensions(dimensions: BTreeMap<Dimension, QuotaBound>) -> Self {
        Self { dimensions }
    }

    /// Returns the composed bound for one dimension when any source carries it.
    pub fn get(&self, dimension: &Dimension) -> Option<QuotaBound> {
        self.dimensions.get(dimension).copied()
    }

    /// Iterates over composed dimensions in deterministic order.
    pub fn iter(&self) -> impl Iterator<Item = (&Dimension, &QuotaBound)> {
        self.dimensions.iter()
    }
}

/// Composes private and team allocation policies dimension by dimension.
///
/// Finite values sum. `Unlimited` in any source makes that dimension unlimited;
/// a dimension absent from every source contributes nothing.
pub fn virtual_quota<'a>(sources: impl IntoIterator<Item = &'a QuotaPolicy>) -> VirtualQuota {
    let _ = sources;
    todo!()
}

/// Observed month-to-date usage by dimension.
pub struct UsageTotals {
    dimensions: BTreeMap<Dimension, u64>,
}

impl UsageTotals {
    /// Creates empty usage totals.
    pub fn empty() -> Self {
        Self {
            dimensions: BTreeMap::new(),
        }
    }

    /// Creates usage totals from validated dimension entries.
    pub fn from_dimensions(dimensions: BTreeMap<Dimension, u64>) -> Self {
        Self { dimensions }
    }

    /// Returns observed usage for one dimension.
    pub fn get(&self, dimension: &Dimension) -> u64 {
        self.dimensions.get(dimension).copied().unwrap_or(0)
    }
}

/// The UTC calendar-month enforcement period.
pub struct QuotaPeriod {
    starts_at_unix: u64,
    resets_at_unix: u64,
}

impl QuotaPeriod {
    /// Creates a validated quota period.
    pub fn new(starts_at_unix: u64, resets_at_unix: u64) -> Result<Self, QuotaError> {
        let _ = (starts_at_unix, resets_at_unix);
        todo!()
    }

    /// Returns the inclusive period start.
    pub fn starts_at_unix(&self) -> u64 {
        self.starts_at_unix
    }

    /// Returns the exclusive reset instant.
    pub fn resets_at_unix(&self) -> u64 {
        self.resets_at_unix
    }
}

/// One exhausted finite dimension.
#[derive(Debug)]
pub struct QuotaExhaustion {
    dimension: Dimension,
    limit: u64,
    used: u64,
    resets_at_unix: u64,
}

impl QuotaExhaustion {
    /// Creates an exhaustion fact.
    pub fn new(dimension: Dimension, limit: u64, used: u64, resets_at_unix: u64) -> Self {
        Self {
            dimension,
            limit,
            used,
            resets_at_unix,
        }
    }

    /// Returns the exhausted dimension.
    pub fn dimension(&self) -> &Dimension {
        &self.dimension
    }

    /// Returns the finite limit.
    pub fn limit(&self) -> u64 {
        self.limit
    }

    /// Returns usage at request start.
    pub fn used(&self) -> u64 {
        self.used
    }

    /// Returns the quota reset instant.
    pub fn resets_at_unix(&self) -> u64 {
        self.resets_at_unix
    }
}

/// The enforcement outcome for one request.
#[derive(Debug)]
pub enum QuotaDecision {
    /// Every finite applicable dimension has remaining capacity.
    Allow,
    /// At least one finite applicable dimension is exhausted.
    Exhausted(QuotaExhaustion),
}

/// Enforces every finite applicable dimension at request start.
pub fn enforce(
    quota: &VirtualQuota,
    usage: &UsageTotals,
    model: &ModelId,
    period: &QuotaPeriod,
) -> QuotaDecision {
    let _ = (quota, usage, model, period);
    todo!()
}

/// Validation failures in the quota model.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum QuotaError {
    /// A model id is empty or otherwise invalid.
    InvalidModelId,
    /// The quota period does not have positive duration.
    InvalidPeriod,
}

impl QuotaError {
    /// Returns the stable error code used at boundaries.
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidModelId => "invalid_model_id",
            Self::InvalidPeriod => "invalid_quota_period",
        }
    }
}
