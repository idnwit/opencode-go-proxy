//! The model-alias table and its deterministic weighted selection.
//!
//! Implements `docs/specs/core/10-model-aliases.md`: an alias is a
//! client-facing id mapping to 1..N weighted `(provider, model)` targets.
//! Resolution is the provider router's only client-model admission path; this
//! module owns the pure selection function and the shared table the pool-sync
//! loop replaces each successful round.
//!
//! Selection is weighted rendezvous hashing over sorted available target ids,
//! keyed by the affinity key. It is a pure function of its inputs, so a
//! session keeps its target while that target stays available without any
//! stored mapping: the same key over the same target set always recomputes the
//! same winner. The affinity key is the client session id when present, else an
//! in-memory digest of the presented downstream credential; it is never
//! persisted or logged.

use std::collections::BTreeMap;
use std::sync::Arc;

use parking_lot::RwLock;

use ocp_internal_api::AliasWire;
use ocp_storage_contract::{AliasDefinition, AliasTarget, StorageError};

/// Shared alias table replaced wholesale by each successful pool-sync round.
///
/// Interior mutability is one scope-local `RwLock` per
/// `.rules/architecture.md` §Ownership: reads clone one definition, writes
/// replace the whole map, and no guard crosses an await point or I/O.
#[derive(Clone, Default)]
pub struct SharedAliases {
    inner: Arc<RwLock<BTreeMap<String, AliasDefinition>>>,
}

impl SharedAliases {
    /// Creates an empty alias table.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the whole table from one authoritative sync payload.
    ///
    /// Invalid definitions are dropped with a log rather than failing the
    /// round: one bad alias must never take the pool sync down, and the
    /// proxy must not serve a definition it cannot validate.
    pub fn replace_all(&self, aliases: &[AliasWire]) {
        let mut next = BTreeMap::new();
        for wire in aliases {
            match definition_from_wire(wire) {
                Ok(definition) => {
                    if next
                        .insert(definition.id().to_owned(), definition)
                        .is_some()
                    {
                        tracing::warn!(
                            alias = wire.id(),
                            "duplicate alias id from sync; last wins"
                        );
                    }
                }
                Err(_) => {
                    tracing::warn!(
                        alias = wire.id(),
                        "invalid alias definition from sync dropped"
                    );
                }
            }
        }
        *self.inner.write() = next;
    }

    /// Replaces the table with already validated definitions.
    pub fn replace_definitions(&self, definitions: Vec<AliasDefinition>) {
        *self.inner.write() = definitions
            .into_iter()
            .map(|definition| (definition.id().to_owned(), definition))
            .collect();
    }

    /// Reads one alias definition by exact, case-sensitive id.
    pub(crate) fn get(&self, id: &str) -> Option<AliasDefinition> {
        self.inner.read().get(id).cloned()
    }

    /// Returns every definition in deterministic id order.
    pub(crate) fn definitions(&self) -> Vec<AliasDefinition> {
        self.inner.read().values().cloned().collect()
    }

    /// Returns whether no alias is installed.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.inner.read().is_empty()
    }
}

/// Converts one wire entry through the storage-contract validators, so the
/// proxy enforces the same id, bound, uniqueness, and weight rules as the
/// console write path.
fn definition_from_wire(wire: &AliasWire) -> Result<AliasDefinition, StorageError> {
    let targets = wire
        .targets()
        .iter()
        .map(|target| {
            AliasTarget::new(target.provider(), target.model(), target.weight())
                .map(|valid| valid.with_native_stop(target.native_stop()))
        })
        .collect::<Result<Vec<_>, _>>()?;
    AliasDefinition::new(wire.id(), targets)
}

/// Derives the affinity key: the client session id when present, else a
/// digest of the downstream credential.
///
/// The digest is in-memory only and never logged; it exists so callers without
/// a session header still pin deterministically per credential.
pub(crate) fn affinity_key(session_id: Option<&str>, credential: &str) -> String {
    match session_id {
        Some(session) => session.to_owned(),
        None => format!("cred-{:016x}", fnv1a(credential.as_bytes())),
    }
}

/// FNV-1a over the input bytes.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// SplitMix64 finalizer: spreads nearby FNV inputs before the exponential
/// race, so structured session ids never bias one target.
fn mix(mut value: u64) -> u64 {
    value ^= value >> 30;
    value = value.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    value ^= value >> 27;
    value = value.wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

/// Weighted rendezvous score of one target for one affinity key.
///
/// The exponential-race form `-ln(u) / weight` makes each target win with
/// probability proportional to its weight while staying consistent: removing
/// another target never changes the relative race between the rest.
fn score(affinity: &str, target: &AliasTarget) -> f64 {
    let mut hash = fnv1a(affinity.as_bytes());
    hash = mix(hash ^ fnv1a(target.provider().as_bytes()));
    hash = mix(hash ^ fnv1a(target.model().as_bytes()));
    // 53 bits are exactly representable; the +0.5 keeps u inside (0, 1).
    let unit = ((hash >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
    -unit.ln() / f64::from(target.weight())
}

/// Selects one available, positive-weight target for an affinity key.
///
/// Targets are filtered by `available` and by positive weight, then sorted by
/// `(provider, model)` so iteration order never depends on input order.
/// Returns `None` when nothing remains.
pub(crate) fn select_target<'a>(
    targets: &'a [AliasTarget],
    affinity: &str,
    available: impl Fn(&AliasTarget) -> bool,
) -> Option<&'a AliasTarget> {
    let mut candidates: Vec<&AliasTarget> = targets
        .iter()
        .filter(|target| target.weight() > 0 && available(target))
        .collect();
    candidates.sort_by(|left, right| {
        left.provider()
            .cmp(right.provider())
            .then_with(|| left.model().cmp(right.model()))
    });
    let mut best: Option<(&AliasTarget, f64)> = None;
    for target in candidates {
        let score = score(affinity, target);
        // The exponential race's smallest draw wins, giving each target a
        // win probability proportional to its weight.
        if best.is_none_or(|(_, best_score)| score < best_score) {
            best = Some((target, score));
        }
    }
    best.map(|(target, _)| target)
}

#[cfg(test)]
mod tests;
