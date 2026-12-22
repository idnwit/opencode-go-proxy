use std::collections::BTreeMap;

use ocp_kernel_quota::{
    Dimension, ModelId, QuotaBound, QuotaDecision, QuotaError, QuotaPeriod, QuotaPolicy,
    UsageTotals, enforce, virtual_quota,
};

fn model(id: &str) -> ModelId {
    ModelId::new(id).expect("test model ids are valid")
}

fn policy(entries: &[(Dimension, QuotaBound)]) -> QuotaPolicy {
    QuotaPolicy::from_dimensions(entries.iter().cloned().collect())
}

fn usage(entries: &[(Dimension, u64)]) -> UsageTotals {
    UsageTotals::from_dimensions(entries.iter().cloned().collect())
}

fn jan_2024() -> QuotaPeriod {
    QuotaPeriod::new(1_704_067_200, 1_706_745_600).expect("aligned january period")
}

#[test]
fn model_id_rejects_empty_whitespace_and_control() {
    for case in [
        "",
        "has space",
        "with\ttab",
        "with\nnewline",
        "\u{7}control",
    ] {
        assert_eq!(
            ModelId::new(case),
            Err(QuotaError::InvalidModelId),
            "case={case:?}"
        );
    }
}

#[test]
fn model_id_accepts_exact_upstream_ids() {
    for case in [
        "claude-sonnet-4-5",
        "kimi-k2-0905-preview",
        "anthropic/claude",
    ] {
        assert_eq!(
            ModelId::new(case).expect("valid").as_str(),
            case,
            "case={case}"
        );
    }
}

#[test]
fn virtual_quota_sums_finite_dimensions_across_sources() {
    let private = policy(&[(Dimension::CostTotal, QuotaBound::Finite(100))]);
    let team_a = policy(&[(Dimension::CostTotal, QuotaBound::Finite(50))]);
    let team_b = policy(&[(Dimension::CostTotal, QuotaBound::Finite(25))]);
    let quota = virtual_quota([&private, &team_a, &team_b]);
    assert_eq!(
        quota.get(&Dimension::CostTotal),
        Some(QuotaBound::Finite(175))
    );
    assert_eq!(quota.source_count(), 3);
}

#[test]
fn virtual_quota_unlimited_in_any_source_wins() {
    let finite = policy(&[(Dimension::CostTotal, QuotaBound::Finite(1_000))]);
    let unlimited = policy(&[(Dimension::CostTotal, QuotaBound::Unlimited)]);
    for case in [
        virtual_quota([&finite, &unlimited]),
        virtual_quota([&unlimited, &finite]),
    ] {
        assert_eq!(
            case.get(&Dimension::CostTotal),
            Some(QuotaBound::Unlimited),
            "unlimited must win regardless of order"
        );
    }
}

#[test]
fn virtual_quota_absent_dimension_contributes_nothing() {
    let source = policy(&[(
        Dimension::CostModel(model("glm-5.3")),
        QuotaBound::Finite(10),
    )]);
    let quota = virtual_quota([&source]);
    assert_eq!(quota.get(&Dimension::CostTotal), None);
    assert_eq!(quota.get(&Dimension::CostModel(model("kimi-k2"))), None);
}

#[test]
fn virtual_quota_composition_matches_independent_recompute() {
    // Independent oracle: recompute the dimension-wise sum from scratch.
    let dim = Dimension::CostModel(model("claude-sonnet-4-5"));
    let amounts = [
        Some(QuotaBound::Finite(7)),
        None,
        Some(QuotaBound::Finite(13)),
        Some(QuotaBound::Finite(29)),
    ];
    let policies: Vec<QuotaPolicy> = amounts
        .iter()
        .map(|entry| match entry {
            Some(bound) => policy(&[(dim.clone(), *bound)]),
            None => QuotaPolicy::empty(),
        })
        .collect();
    let quota = virtual_quota(policies.iter());
    let want: u64 = amounts
        .iter()
        .filter_map(|e| match e {
            Some(QuotaBound::Finite(a)) => Some(*a),
            _ => None,
        })
        .sum();
    assert_eq!(
        quota.get(&dim),
        Some(QuotaBound::Finite(want)),
        "composition must equal dimension-wise sum of sources"
    );
}

#[test]
fn enforce_allows_when_usage_below_all_limits() {
    let source = policy(&[
        (Dimension::CostTotal, QuotaBound::Finite(5_000)),
        (
            Dimension::CostModel(model("kimi-k2")),
            QuotaBound::Finite(1_000),
        ),
    ]);
    let quota = virtual_quota([&source]);
    let totals = usage(&[
        (Dimension::CostTotal, 4_999),
        (Dimension::CostModel(model("kimi-k2")), 999),
    ]);
    let decision = enforce(&quota, &totals, &model("kimi-k2"), &jan_2024());
    assert!(
        matches!(decision, QuotaDecision::Allow),
        "decision={decision:?}"
    );
}

#[test]
fn enforce_blocks_exhausted_finite_dimension_naming_it_and_reset() {
    let source = policy(&[(Dimension::CostTotal, QuotaBound::Finite(1_000))]);
    let quota = virtual_quota([&source]);
    let totals = usage(&[(Dimension::CostTotal, 1_500)]);
    let decision = enforce(&quota, &totals, &model("kimi-k2"), &jan_2024());
    let QuotaDecision::Exhausted(exhaustion) = decision else {
        panic!("decision={decision:?}");
    };
    assert_eq!(exhaustion.dimension(), &Dimension::CostTotal);
    assert_eq!(exhaustion.limit(), 1_000);
    assert_eq!(exhaustion.used(), 1_500);
    assert_eq!(exhaustion.resets_at_unix(), 1_706_745_600);
}

#[test]
fn enforce_blocks_at_exactly_the_limit() {
    let source = policy(&[(Dimension::CostTotal, QuotaBound::Finite(100))]);
    let quota = virtual_quota([&source]);
    let totals = usage(&[(Dimension::CostTotal, 100)]);
    let decision = enforce(&quota, &totals, &model("kimi-k2"), &jan_2024());
    assert!(
        matches!(decision, QuotaDecision::Exhausted(_)),
        "usage at the limit leaves no remaining capacity: {decision:?}"
    );
}

#[test]
fn enforce_model_dimension_applies_only_to_matching_model() {
    let source = policy(&[(
        Dimension::CostModel(model("kimi-k2")),
        QuotaBound::Finite(10),
    )]);
    let quota = virtual_quota([&source]);
    let totals = usage(&[(Dimension::CostModel(model("kimi-k2")), 10)]);

    let blocked = enforce(&quota, &totals, &model("kimi-k2"), &jan_2024());
    assert!(
        matches!(blocked, QuotaDecision::Exhausted(_)),
        "exhausted model must block: {blocked:?}"
    );

    let other = enforce(&quota, &totals, &model("claude-sonnet-4-5"), &jan_2024());
    assert!(
        matches!(other, QuotaDecision::Allow),
        "exhaustion of kimi-k2 must not block a claude request: {other:?}"
    );
}

#[test]
fn enforce_checks_cost_dimensions() {
    let source = policy(&[(
        Dimension::CostModel(model("kimi-k2")),
        QuotaBound::Finite(42),
    )]);
    let quota = virtual_quota([&source]);
    let totals = usage(&[(Dimension::CostModel(model("kimi-k2")), 42)]);
    let decision = enforce(&quota, &totals, &model("kimi-k2"), &jan_2024());
    let QuotaDecision::Exhausted(exhaustion) = decision else {
        panic!("decision={decision:?}");
    };
    assert_eq!(
        exhaustion.dimension(),
        &Dimension::CostModel(model("kimi-k2"))
    );
}

#[test]
fn enforce_unlimited_dimension_never_exhausts() {
    let source = policy(&[(Dimension::CostTotal, QuotaBound::Unlimited)]);
    let quota = virtual_quota([&source]);
    let totals = usage(&[(Dimension::CostTotal, u64::MAX - 1)]);
    let decision = enforce(&quota, &totals, &model("kimi-k2"), &jan_2024());
    assert!(
        matches!(decision, QuotaDecision::Allow),
        "decision={decision:?}"
    );
}

#[test]
fn enforce_zero_sources_fully_blocked() {
    let quota = virtual_quota(std::iter::empty::<&QuotaPolicy>());
    assert!(!quota.has_sources());
    let decision = enforce(
        &quota,
        &UsageTotals::empty(),
        &model("kimi-k2"),
        &jan_2024(),
    );
    assert!(
        matches!(decision, QuotaDecision::NoQuotaSources),
        "member with zero quota sources is fully blocked: {decision:?}"
    );
}

#[test]
fn enforce_empty_or_unlimited_sources_are_unmetered_not_blocked() {
    for (name, source) in [
        ("empty-policy", QuotaPolicy::empty()),
        (
            "all-unlimited",
            policy(&[
                (Dimension::CostTotal, QuotaBound::Unlimited),
                (
                    Dimension::CostModel(model("kimi-k2")),
                    QuotaBound::Unlimited,
                ),
            ]),
        ),
    ] {
        let quota = virtual_quota([&source]);
        assert!(quota.has_sources(), "case={name}");
        let decision = enforce(
            &quota,
            &UsageTotals::empty(),
            &model("kimi-k2"),
            &jan_2024(),
        );
        assert!(
            matches!(decision, QuotaDecision::Allow),
            "case={name} decision={decision:?}"
        );
    }
}

#[test]
fn quota_period_containing_resolves_calendar_month() {
    for (case, now, want_start, want_reset) in [
        (
            "jan-2024",
            1_705_320_000u64,
            1_704_067_200u64,
            1_706_745_600u64,
        ),
        ("leap-feb-2024", 1_707_868_800, 1_706_745_600, 1_709_251_200),
        (
            "nonleap-feb-2023",
            1_675_209_600,
            1_675_209_600,
            1_677_628_800,
        ),
        (
            "december-rollover",
            1_733_011_200,
            1_733_011_200,
            1_735_689_600,
        ),
        (
            "last-instant-of-month",
            1_706_745_599,
            1_704_067_200,
            1_706_745_600,
        ),
        (
            "first-instant-of-month",
            1_706_745_600,
            1_706_745_600,
            1_709_251_200,
        ),
    ] {
        let period = QuotaPeriod::containing(now);
        assert_eq!(
            (period.starts_at_unix(), period.resets_at_unix()),
            (want_start, want_reset),
            "case={case}"
        );
    }
}

#[test]
fn quota_period_new_validates_alignment() {
    for (case, start, reset, ok) in [
        ("aligned-january", 1_704_067_200u64, 1_706_745_600u64, true),
        ("not-midnight", 1_704_067_201, 1_706_745_600, false),
        ("not-first-of-month", 1_704_153_600, 1_706_745_600, false),
        ("two-months", 1_704_067_200, 1_709_251_200, false),
        ("zero-duration", 1_704_067_200, 1_704_067_200, false),
        ("inverted", 1_706_745_600, 1_704_067_200, false),
    ] {
        assert_eq!(QuotaPeriod::new(start, reset).is_ok(), ok, "case={case}");
    }
}

#[test]
fn quota_period_roundtrip_containing_then_new() {
    let period = QuotaPeriod::containing(1_705_320_000);
    assert!(
        QuotaPeriod::new(period.starts_at_unix(), period.resets_at_unix()).is_ok(),
        "a containing() period must always satisfy new() validation"
    );
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(QuotaError::InvalidModelId.code(), "invalid_model_id");
    assert_eq!(QuotaError::InvalidPeriod.code(), "invalid_quota_period");
}

#[test]
fn finite_amounts_saturate_instead_of_overflowing() {
    let a = policy(&[(Dimension::CostTotal, QuotaBound::Finite(u64::MAX - 1))]);
    let b = policy(&[(Dimension::CostTotal, QuotaBound::Finite(u64::MAX - 1))]);
    let quota = virtual_quota([&a, &b]);
    assert_eq!(
        quota.get(&Dimension::CostTotal),
        Some(QuotaBound::Finite(u64::MAX)),
        "sum must saturate, never wrap"
    );
}

#[test]
fn virtual_quota_iteration_is_deterministic() {
    let mut entries = BTreeMap::new();
    entries.insert(Dimension::CostTotal, QuotaBound::Finite(1));
    entries.insert(
        Dimension::CostModel(model("kimi-k2")),
        QuotaBound::Finite(2),
    );
    let source = QuotaPolicy::from_dimensions(entries);
    let quota = virtual_quota([&source]);
    let order: Vec<&Dimension> = quota.iter().map(|(d, _)| d).collect();
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted, "BTreeMap iteration must be sorted");
}

#[test]
fn dimension_wire_keys_match_quota_policy_serialization() {
    let cases = [
        (Dimension::CostTotal, "cost.total"),
        (
            Dimension::CostModel(model("muse-large")),
            "cost.models.muse-large",
        ),
    ];
    for (dimension, want) in cases {
        assert_eq!(dimension.wire_key(), want, "case={want}");
    }
}

#[test]
fn model_costs_sum_into_total_and_exact_model() {
    let totals = UsageTotals::from_model_costs([
        ("kimi-k2", 30),
        ("", 5),
        ("kimi-k2", 12),
        ("glm-5.3", u64::MAX),
    ]);
    for (dimension, want) in [
        (Dimension::CostTotal, u64::MAX),
        (Dimension::CostModel(model("kimi-k2")), 42),
        (Dimension::CostModel(model("other")), 0),
    ] {
        assert_eq!(totals.get(&dimension), want, "case={dimension:?}");
    }
}
