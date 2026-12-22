use std::collections::BTreeMap;

use crate::{Dimension, ModelId, QuotaBound, QuotaError, VirtualQuota, month};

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

    /// Sums per-model micro-USD costs into the total and per-model dimensions.
    ///
    /// A group that is not a valid model id (usage without a model) counts
    /// toward the total only. Sums saturate.
    pub fn from_model_costs<'a>(rows: impl IntoIterator<Item = (&'a str, u64)>) -> Self {
        let mut dimensions = BTreeMap::<Dimension, u64>::new();
        let mut add = |dimension, amount| {
            let total = dimensions.entry(dimension).or_insert(0u64);
            *total = total.saturating_add(amount);
        };
        for (model, micro_usd) in rows {
            add(Dimension::CostTotal, micro_usd);
            if let Ok(model) = ModelId::new(model) {
                add(Dimension::CostModel(model), micro_usd);
            }
        }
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
    ///
    /// The interval `[starts_at_unix, resets_at_unix)` must span exactly one
    /// aligned UTC calendar month, matching the upstream reset cadence.
    pub fn new(starts_at_unix: u64, resets_at_unix: u64) -> Result<Self, QuotaError> {
        if month::aligned_month(starts_at_unix, resets_at_unix).is_some() {
            Ok(Self {
                starts_at_unix,
                resets_at_unix,
            })
        } else {
            Err(QuotaError::InvalidPeriod)
        }
    }

    /// Returns the quota period of the UTC calendar month containing `now_unix`.
    pub fn containing(now_unix: u64) -> Self {
        let (starts_at_unix, resets_at_unix) = month::containing_month(now_unix);
        Self {
            starts_at_unix,
            resets_at_unix,
        }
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
    pub(crate) fn new(dimension: Dimension, limit: u64, used: u64, resets_at_unix: u64) -> Self {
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
    /// The member has no quota sources at all, so every request rejects.
    NoQuotaSources,
}

/// Enforces every finite applicable dimension at request start.
///
/// Total dimensions always apply; per-model dimensions apply only when their
/// exact model id matches the request model. A member with zero quota sources
/// is fully blocked. Enforcement happens only at request start: in-flight
/// requests and streams finish regardless.
pub fn enforce(
    quota: &VirtualQuota,
    usage: &UsageTotals,
    model: &ModelId,
    period: &QuotaPeriod,
) -> QuotaDecision {
    if !quota.has_sources() {
        return QuotaDecision::NoQuotaSources;
    }
    for (dimension, bound) in quota.iter() {
        let QuotaBound::Finite(limit) = bound else {
            continue;
        };
        if !dimension.applies_to(model) {
            continue;
        }
        let used = usage.get(dimension);
        if used >= *limit {
            return QuotaDecision::Exhausted(QuotaExhaustion::new(
                dimension.clone(),
                *limit,
                used,
                period.resets_at_unix(),
            ));
        }
    }
    QuotaDecision::Allow
}
