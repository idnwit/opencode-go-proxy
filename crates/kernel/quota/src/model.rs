use std::collections::BTreeMap;

use crate::QuotaError;

/// An exact upstream model identifier.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ModelId {
    value: String,
}

impl ModelId {
    /// Creates a validated exact model identifier.
    ///
    /// Model ids are exact upstream ids: non-empty, free of whitespace and
    /// control characters. No pattern syntax exists in v1.
    pub fn new(value: impl Into<String>) -> Result<Self, QuotaError> {
        let value = value.into();
        let valid = !value.is_empty()
            && value.len() <= 256
            && value.chars().all(|c| !c.is_control() && !c.is_whitespace());
        if valid {
            Ok(Self { value })
        } else {
            Err(QuotaError::InvalidModelId)
        }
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

impl Dimension {
    /// Returns whether a request for `model` can consume this dimension.
    pub(crate) fn applies_to(&self, model: &ModelId) -> bool {
        match self {
            Self::TokensTotal | Self::CostTotal => true,
            Self::TokensModel(id) | Self::CostModel(id) => id == model,
        }
    }

    /// Returns the stable wire key of this dimension (`tokens.total`,
    /// `tokens.models.<id>`, `cost.total`, `cost.models.<id>`), matching the
    /// quota-policy serialization of `docs/specs/console/02-quota.md` so
    /// error messages name the exact dimension operators set.
    pub fn wire_key(&self) -> String {
        match self {
            Self::TokensTotal => "tokens.total".to_owned(),
            Self::CostTotal => "cost.total".to_owned(),
            Self::TokensModel(id) => format!("tokens.models.{}", id.as_str()),
            Self::CostModel(id) => format!("cost.models.{}", id.as_str()),
        }
    }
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
