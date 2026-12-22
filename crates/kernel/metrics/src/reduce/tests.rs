use super::*;
use crate::types::{GaugeAggregate, HistogramValue, MetricName};

fn labels(pairs: &[(&str, &str)]) -> LabelSet {
    LabelSet::new(
        pairs
            .iter()
            .map(|(key, value)| Label::new(key, value).expect("label"))
            .collect(),
    )
    .expect("label set")
}

fn query(matchers: Vec<LabelMatcher>, group_by: &[&str], aggregation: Aggregation) -> RangeQuery {
    RangeQuery::new(
        MetricName::new("ocp_test").expect("metric"),
        matchers,
        0,
        120,
        Some(Resolution::Minute),
        group_by.iter().map(|key| (*key).to_owned()).collect(),
        aggregation,
    )
    .expect("query")
}

fn reduce(
    samples: &[SampleValue],
    aggregation: Aggregation,
) -> Result<Option<f64>, TimeseriesError> {
    let query = query(Vec::new(), &[], aggregation);
    let mut fold = RangeFold::new(&query)?;
    for sample in samples {
        fold.add(&LabelSet::empty(), 0, sample.clone());
    }
    let streams = fold.finish()?;
    Ok(streams.first().map(|stream| stream.points[0].value))
}

#[test]
fn every_kind_reduces_with_its_documented_meaning() {
    let counters = [SampleValue::Counter(60), SampleValue::Counter(180)];
    let gauge = |count, sum, min, max, last| {
        SampleValue::Gauge(GaugeAggregate {
            count,
            sum,
            min,
            max,
            last,
            last_ts_unix_s: 30,
        })
    };
    let gauges = [
        gauge(2, 14.0, 4.0, 10.0, 10.0),
        gauge(1, 2.0, 2.0, 2.0, 2.0),
    ];
    let hist = |counts, sum, count| {
        SampleValue::Histogram(HistogramValue::new(vec![100], counts, sum, count).expect("hist"))
    };
    let histograms = [hist(vec![2, 0], 60, 2), hist(vec![0, 1], 300, 1)];
    let cases: [(&str, &[SampleValue], Aggregation, f64); 15] = [
        ("counter-sum", &counters, Aggregation::Sum, 240.0),
        ("counter-avg", &counters, Aggregation::Avg, 120.0),
        ("counter-min", &counters, Aggregation::Min, 60.0),
        ("counter-max", &counters, Aggregation::Max, 180.0),
        ("counter-rate", &counters, Aggregation::Rate, 4.0),
        (
            "gauge-sum-is-latest-levels",
            &gauges,
            Aggregation::Sum,
            12.0,
        ),
        (
            "gauge-avg-weights-by-count",
            &gauges,
            Aggregation::Avg,
            16.0 / 3.0,
        ),
        ("gauge-min", &gauges, Aggregation::Min, 2.0),
        ("gauge-max", &gauges, Aggregation::Max, 10.0),
        ("gauge-rate", &gauges, Aggregation::Rate, 0.2),
        (
            "histogram-sum-is-observed-total",
            &histograms,
            Aggregation::Sum,
            360.0,
        ),
        ("histogram-avg", &histograms, Aggregation::Avg, 120.0),
        ("histogram-min", &histograms, Aggregation::Min, 60.0),
        ("histogram-max", &histograms, Aggregation::Max, 300.0),
        (
            "histogram-rate-counts",
            &histograms,
            Aggregation::Rate,
            0.05,
        ),
    ];
    for (name, samples, aggregation, want) in cases {
        let got = reduce(samples, aggregation).expect(name).expect(name);
        assert!(
            (got - want).abs() < 1e-9,
            "case={name} got={got} want={want}"
        );
    }
}

#[test]
fn incompatible_samples_are_rejected() {
    let mixed = [
        SampleValue::Counter(1),
        SampleValue::Gauge(GaugeAggregate::single(1.0, 0)),
    ];
    let reversed = [mixed[1].clone(), mixed[0].clone()];
    let cases: [(&str, &[SampleValue], Aggregation); 4] = [
        ("counter-then-gauge", &mixed, Aggregation::Sum),
        ("gauge-then-counter", &reversed, Aggregation::Avg),
        ("counter-quantile", &mixed[..1], Aggregation::Quantile(0.5)),
        ("gauge-quantile", &mixed[1..], Aggregation::Quantile(0.5)),
    ];
    for (name, samples, aggregation) in cases {
        assert_eq!(
            reduce(samples, aggregation),
            Err(TimeseriesError::IncompatibleMerge),
            "case={name}"
        );
    }
}

#[test]
fn matchers_select_series_and_group_by_picks_output_labels() {
    let series = labels(&[("model", "m1"), ("provider", "p1")]);
    let eq = |value: &str| LabelMatcher::Eq("provider".into(), value.into());
    let cases = [
        (
            "no-group-collapses",
            vec![],
            &[][..],
            Some(LabelSet::empty()),
        ),
        (
            "group-keeps-named",
            vec![eq("p1")],
            &["provider", "absent"][..],
            Some(labels(&[("provider", "p1")])),
        ),
        ("eq-mismatch", vec![eq("p2")], &[][..], None),
        (
            "in-mismatch",
            vec![LabelMatcher::In("model".into(), vec!["m2".into()])],
            &[][..],
            None,
        ),
        (
            "absent-label",
            vec![LabelMatcher::Eq("absent".into(), "x".into())],
            &[][..],
            None,
        ),
    ];
    for (name, matchers, group_by, want) in cases {
        let query = query(matchers, group_by, Aggregation::Sum);
        let fold = RangeFold::new(&query).expect(name);
        assert_eq!(fold.project(&series), want, "case={name}");
    }
}
