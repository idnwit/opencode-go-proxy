use std::collections::BTreeMap;

use crate::{Dimension, QuotaBound, QuotaPolicy};

/// The derived dimension-wise sum of all quota sources for one member.
///
/// A virtual quota is derived, never stored: it is recomputed from the
/// member's private policy plus the face-value policy of every team they
/// belong to on every check. Whether the member had any sources at all is
/// tracked because a member with zero quota sources is fully blocked, while
/// a member whose sources carry no finite dimension is unmetered.
pub struct VirtualQuota {
    dimensions: BTreeMap<Dimension, QuotaBound>,
    source_count: usize,
}

impl VirtualQuota {
    /// Creates a virtual quota from composed dimension entries.
    ///
    /// The composed quota is treated as having at least one source: even an
    /// empty or all-unlimited policy is a source. Use [`virtual_quota`] when
    /// deriving enforcement state so zero-source members stay distinguishable.
    pub fn from_dimensions(dimensions: BTreeMap<Dimension, QuotaBound>) -> Self {
        Self::from_parts(dimensions, 1)
    }

    /// Creates a virtual quota from composed dimension entries plus the exact
    /// number of allocation sources that fed the composition.
    pub(crate) fn from_parts(
        dimensions: BTreeMap<Dimension, QuotaBound>,
        source_count: usize,
    ) -> Self {
        Self {
            dimensions,
            source_count,
        }
    }

    /// Returns the composed bound for one dimension when any source carries it.
    pub fn get(&self, dimension: &Dimension) -> Option<QuotaBound> {
        self.dimensions.get(dimension).copied()
    }

    /// Iterates over composed dimensions in deterministic order.
    pub fn iter(&self) -> impl Iterator<Item = (&Dimension, &QuotaBound)> {
        self.dimensions.iter()
    }

    /// Returns how many allocation sources fed this composition.
    pub fn source_count(&self) -> usize {
        self.source_count
    }

    /// Returns whether the member had at least one quota source.
    pub fn has_sources(&self) -> bool {
        self.source_count > 0
    }
}

/// Composes private and team allocation policies dimension by dimension.
///
/// Finite values sum. `Unlimited` in any source makes that dimension unlimited;
/// a dimension absent from every source contributes nothing.
pub fn virtual_quota<'a>(sources: impl IntoIterator<Item = &'a QuotaPolicy>) -> VirtualQuota {
    let mut dimensions = BTreeMap::<Dimension, QuotaBound>::new();
    let mut unlimited = std::collections::BTreeSet::<Dimension>::new();
    let mut source_count = 0usize;
    for source in sources {
        source_count += 1;
        for (dimension, bound) in source.iter() {
            match bound {
                QuotaBound::Unlimited => {
                    unlimited.insert(dimension.clone());
                    dimensions.insert(dimension.clone(), QuotaBound::Unlimited);
                }
                QuotaBound::Finite(amount) => {
                    if unlimited.contains(dimension) {
                        continue;
                    }
                    let entry = dimensions
                        .entry(dimension.clone())
                        .or_insert(QuotaBound::Finite(0));
                    if let QuotaBound::Finite(total) = entry {
                        *total = total.saturating_add(*amount);
                    }
                }
            }
        }
    }
    VirtualQuota::from_parts(dimensions, source_count)
}
