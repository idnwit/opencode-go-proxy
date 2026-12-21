//! Property-style tests for the alias selection invariants of
//! `docs/specs/core/10-model-aliases.md`.

use std::collections::HashMap;

use ocp_internal_api::{AliasTargetWire, AliasWire};

use super::*;

fn target(provider: &str, model: &str, weight: u32) -> AliasTarget {
    AliasTarget::new(provider, model, weight).expect("valid target")
}

fn wire(id: &str, targets: &[(&str, &str, u32)]) -> AliasWire {
    AliasWire::new(
        id,
        targets
            .iter()
            .map(|(provider, model, weight)| AliasTargetWire::new(*provider, *model, *weight))
            .collect(),
    )
}

fn always(_: &AliasTarget) -> bool {
    true
}

#[test]
fn zero_weight_targets_are_never_selected() {
    let targets = vec![target("p", "drained", 0), target("p", "serving", 1)];
    for index in 0..20_000 {
        let affinity = format!("session-{index}");
        let selected = select_target(&targets, &affinity, always).expect("one target");
        assert_eq!(
            selected.model(),
            "serving",
            "case=zero-weight-drained affinity={affinity}"
        );
    }
    // If the positive-weight filter were removed, the zero-weight target would
    // win here (its score is infinite) instead of yielding nothing.
    assert!(
        select_target(&targets, "session", |target| target.model() != "serving").is_none(),
        "case=zero-weight-excluded-before-availability"
    );
}

#[test]
fn selection_is_deterministic_for_fixed_affinity_targets_and_weights() {
    let targets = vec![
        target("b", "m2", 3),
        target("a", "m1", 5),
        target("c", "m3", 2),
    ];
    let mut seen = std::collections::HashSet::new();
    for index in 0..2_000 {
        let affinity = format!("session-{index}");
        let first = select_target(&targets, &affinity, always).expect("target");
        let second = select_target(&targets, &affinity, always).expect("target");
        assert_eq!(
            (first.provider(), first.model()),
            (second.provider(), second.model()),
            "case=repeat affinity={affinity}"
        );
        seen.insert((first.provider().to_owned(), first.model().to_owned()));
    }
    assert_eq!(seen.len(), 3, "case=every positive target is reachable");
}

#[test]
fn all_zero_weight_slice_selects_nothing() {
    let targets = vec![target("p", "a", 0), target("q", "b", 0)];
    for index in 0..1_000 {
        let affinity = format!("session-{index}");
        assert!(
            select_target(&targets, &affinity, always).is_none(),
            "case=no-positive-weight affinity={affinity}"
        );
    }
}

#[test]
fn selection_moves_when_weights_or_target_set_change() {
    let base = vec![target("p", "a", 1), target("q", "b", 1)];
    let reweighted = vec![target("p", "a", 1_000), target("q", "b", 1)];
    let reduced = vec![target("p", "a", 1)];
    let mut moved_by_weight = false;
    let mut moved_by_set = false;
    for index in 0..2_000 {
        let affinity = format!("session-{index}");
        let original = select_target(&base, &affinity, always).expect("target");
        let weighted = select_target(&reweighted, &affinity, always).expect("target");
        let shrunk = select_target(&reduced, &affinity, always).expect("target");
        moved_by_weight |= original.model() != weighted.model();
        moved_by_set |= original.model() != shrunk.model();
    }
    assert!(moved_by_weight, "case=weights can change the winner");
    assert!(moved_by_set, "case=target set can change the winner");
}

#[test]
fn selection_frequency_approximates_effective_shares() {
    let cases = [
        (
            vec![target("p", "a", 70), target("q", "b", 30)],
            vec![0.70, 0.30],
        ),
        (
            vec![
                target("p", "a", 50),
                target("q", "b", 30),
                target("r", "c", 20),
            ],
            vec![0.50, 0.30, 0.20],
        ),
    ];
    for (targets, expected) in cases {
        let rounds = 40_000;
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for index in 0..rounds {
            let affinity = format!("affinity-key-{index}");
            let selected = select_target(&targets, &affinity, always).expect("target");
            *counts.entry(selected.model()).or_default() += 1;
        }
        for (target, expected) in targets.iter().zip(expected) {
            let share = counts.get(target.model()).copied().unwrap_or(0) as f64 / rounds as f64;
            assert!(
                (share - expected).abs() < 0.02,
                "case=t{} expected={expected} got={share}",
                target.model()
            );
        }
    }
}

#[test]
fn unavailable_targets_are_filtered_and_weights_renormalize() {
    let targets = vec![target("p", "big", 70), target("q", "small", 30)];
    let only_small = |target: &AliasTarget| target.model() != "big";
    for index in 0..5_000 {
        let affinity = format!("session-{index}");
        let selected = select_target(&targets, &affinity, only_small).expect("remaining target");
        assert_eq!(selected.model(), "small", "case=renormalized");
    }
    let none = |_: &AliasTarget| false;
    assert!(
        select_target(&targets, "session", none).is_none(),
        "case=no-target"
    );
}

#[test]
fn session_keeps_target_while_available_and_returns_after_restore() {
    let targets = vec![target("p", "a", 50), target("q", "b", 50)];
    let affinity = "stable-session";
    let first = select_target(&targets, affinity, always)
        .expect("target")
        .model()
        .to_owned();
    for _ in 0..10 {
        let again = select_target(&targets, affinity, always).expect("target");
        assert_eq!(again.model(), first, "case=sticky-while-available");
    }
    let other = |target: &AliasTarget| target.model() != first;
    let moved = select_target(&targets, affinity, other).expect("other target");
    assert_ne!(moved.model(), first, "case: re-resolves when unavailable");
    let restored = select_target(&targets, affinity, always).expect("target");
    assert_eq!(
        restored.model(),
        first,
        "case: rendezvous restores the original target"
    );
}

#[test]
fn replace_all_installs_replaces_whole_table_and_drops_invalid() {
    let table = SharedAliases::new();
    assert!(table.is_empty());
    table.replace_all(&[
        wire("fast", &[("p", "m", 70), ("q", "n", 30)]),
        wire("bad/id", &[("p", "m", 1)]),
        wire("zero", &[("p", "m", 0)]),
    ]);
    assert_eq!(
        table.definitions().len(),
        1,
        "case=invalid definitions dropped"
    );
    let fast = table.get("fast").expect("installed");
    assert_eq!(fast.targets().len(), 2);
    assert!(table.get("bad/id").is_none());
    assert!(table.get("zero").is_none());

    table.replace_all(&[wire("smart", &[("p", "m", 100)])]);
    assert!(table.get("fast").is_none(), "case=whole-table replacement");
    assert!(table.get("smart").is_some());

    table.replace_all(&[]);
    assert!(table.is_empty(), "case=removal round");
}

#[test]
fn affinity_uses_session_then_credential_digest() {
    assert_eq!(
        affinity_key(None, "token-a"),
        affinity_key(None, "token-a"),
        "case=stable"
    );
    assert_ne!(
        affinity_key(None, "token-a"),
        affinity_key(None, "token-b"),
        "case: distinct credentials"
    );
    assert_eq!(
        affinity_key(Some("session-1"), "token-a"),
        "session-1",
        "case: session wins"
    );
}
