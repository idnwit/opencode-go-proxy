//! Saturating sample merge math and histogram quantile estimation.

use crate::types::{GaugeAggregate, HistogramValue, SampleValue, TimeseriesError};

/// Merges an incoming bucket sample into an existing sample of the same kind.
pub fn merge_sample(
    existing: &SampleValue,
    incoming: &SampleValue,
) -> Result<SampleValue, TimeseriesError> {
    match (existing, incoming) {
        (SampleValue::Counter(a), SampleValue::Counter(b)) => {
            Ok(SampleValue::Counter(a.saturating_add(*b)))
        }
        (SampleValue::Gauge(a), SampleValue::Gauge(b)) => Ok(SampleValue::Gauge(merge_gauge(a, b))),
        (SampleValue::Histogram(a), SampleValue::Histogram(b)) => {
            Ok(SampleValue::Histogram(merge_histogram(a, b)?))
        }
        _ => Err(TimeseriesError::IncompatibleMerge),
    }
}

/// Estimates quantile `q` (`0.0..=1.0`) via linear interpolation over histogram buckets.
///
/// Returns `Ok(None)` when the histogram has zero observations (`count == 0`).
pub fn estimate_quantile(hist: &HistogramValue, q: f64) -> Result<Option<f64>, TimeseriesError> {
    if !q.is_finite() || !(0.0..=1.0).contains(&q) {
        return Err(TimeseriesError::InvalidQuantile);
    }
    if hist.count() == 0 {
        return Ok(None);
    }
    let rank = q * (hist.count() as f64);
    let mut cumulative: u64 = 0;
    let bounds = hist.bounds_ms();
    let counts = hist.counts();

    for (idx, &bucket_count) in counts.iter().enumerate() {
        let prev_cum = cumulative;
        cumulative = cumulative.saturating_add(bucket_count);
        if (cumulative as f64) >= rank && bucket_count > 0 {
            if idx == bounds.len() {
                // Observation fell into the +Inf overflow bucket; clamp to highest finite bound.
                let fallback = bounds.last().copied().unwrap_or(0) as f64;
                return Ok(Some(fallback));
            }
            let lower = if idx == 0 {
                0.0
            } else {
                bounds[idx - 1] as f64
            };
            let upper = bounds[idx] as f64;
            let fraction = (rank - (prev_cum as f64)) / (bucket_count as f64);
            return Ok(Some(lower + (upper - lower) * fraction.clamp(0.0, 1.0)));
        }
    }

    Ok(Some(bounds.last().copied().unwrap_or(0) as f64))
}

fn merge_gauge(a: &GaugeAggregate, b: &GaugeAggregate) -> GaugeAggregate {
    let (last, last_ts_unix_s) = if b.last_ts_unix_s >= a.last_ts_unix_s {
        (b.last, b.last_ts_unix_s)
    } else {
        (a.last, a.last_ts_unix_s)
    };
    GaugeAggregate {
        count: a.count.saturating_add(b.count),
        sum: a.sum + b.sum,
        min: a.min.min(b.min),
        max: a.max.max(b.max),
        last,
        last_ts_unix_s,
    }
}

fn merge_histogram(
    a: &HistogramValue,
    b: &HistogramValue,
) -> Result<HistogramValue, TimeseriesError> {
    if a.bounds_ms() != b.bounds_ms() {
        return Err(TimeseriesError::IncompatibleMerge);
    }
    let counts = a
        .counts()
        .iter()
        .zip(b.counts().iter())
        .map(|(x, y)| x.saturating_add(*y))
        .collect();
    HistogramValue::new(
        a.bounds_ms().to_vec(),
        counts,
        a.sum().saturating_add(b.sum()),
        a.count().saturating_add(b.count()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Label, LabelSet, MetricName, SeriesKey};

    #[test]
    fn validates_metric_names_labels_and_canonical_key() {
        assert!(MetricName::new("ocp_requests_total").is_ok());
        assert!(MetricName::new(":custom_01").is_ok());
        for bad in ["", "1bad", "BadCase", "bad-name", &"a".repeat(129)] {
            assert_eq!(
                MetricName::new(bad),
                Err(TimeseriesError::InvalidMetricName)
            );
        }

        let metric = MetricName::new("ocp_tokens_total").expect("valid metric");
        let l1 = Label::new("provider", "opencode-go").expect("valid");
        let l2 = Label::new("model", "beam-contributor").expect("valid");
        let l_dup = Label::new("model", "kimi-k3").expect("valid");
        let set = LabelSet::new(vec![l1, l2, l_dup]).expect("valid label set");
        assert_eq!(set.len(), 2);
        assert_eq!(set.get("model"), Some("kimi-k3"));

        let key = SeriesKey::new(metric, set);
        assert_eq!(
            key.canonical_key(),
            r#"ocp_tokens_total{model="kimi-k3",provider="opencode-go"}"#
        );
    }

    #[test]
    fn enforces_max_label_count() {
        let labels = (0..13)
            .map(|i| Label::new(format!("k{i}"), "v").expect("label"))
            .collect();
        assert_eq!(LabelSet::new(labels), Err(TimeseriesError::TooManyLabels));
    }

    #[test]
    fn merges_counter_gauge_and_histogram_samples() {
        let merged_counter = merge_sample(
            &SampleValue::Counter(u64::MAX - 5),
            &SampleValue::Counter(20),
        )
        .expect("counter merge");
        assert_eq!(merged_counter, SampleValue::Counter(u64::MAX));

        let g_old = SampleValue::Gauge(GaugeAggregate {
            count: 2,
            sum: 10.0,
            min: 3.0,
            max: 7.0,
            last: 7.0,
            last_ts_unix_s: 100,
        });
        let g_new = SampleValue::Gauge(GaugeAggregate {
            count: 1,
            sum: 5.0,
            min: 5.0,
            max: 5.0,
            last: 5.0,
            last_ts_unix_s: 150,
        });
        let merged_gauge = merge_sample(&g_old, &g_new).expect("gauge merge");
        assert_eq!(
            merged_gauge,
            SampleValue::Gauge(GaugeAggregate {
                count: 3,
                sum: 15.0,
                min: 3.0,
                max: 7.0,
                last: 5.0,
                last_ts_unix_s: 150,
            })
        );

        let h1 = HistogramValue::new(vec![100, 500], vec![2, 3, 1], 1_500, 6).expect("hist1");
        let h2 = HistogramValue::new(vec![100, 500], vec![1, 2, 0], 500, 3).expect("hist2");
        let merged_hist = merge_sample(
            &SampleValue::Histogram(h1.clone()),
            &SampleValue::Histogram(h2),
        )
        .expect("hist merge");
        assert_eq!(
            merged_hist,
            SampleValue::Histogram(
                HistogramValue::new(vec![100, 500], vec![3, 5, 1], 2_000, 9).expect("expected")
            )
        );

        let h_bad = HistogramValue::new(vec![100, 600], vec![1, 2, 0], 500, 3).expect("bad");
        assert_eq!(
            merge_sample(&SampleValue::Histogram(h1), &SampleValue::Histogram(h_bad)),
            Err(TimeseriesError::IncompatibleMerge)
        );
    }

    #[test]
    fn merge_is_associative_and_saturating_for_counters() {
        let a = SampleValue::Counter(u64::MAX - 1);
        let b = SampleValue::Counter(u64::MAX - 1);
        let c = SampleValue::Counter(3);
        let ab_c = merge_sample(&merge_sample(&a, &b).expect("ab"), &c).expect("ab_c");
        let a_bc = merge_sample(&a, &merge_sample(&b, &c).expect("bc")).expect("a_bc");
        assert_eq!(ab_c, a_bc);
        assert_eq!(ab_c, SampleValue::Counter(u64::MAX));
    }

    #[test]
    fn rejects_cross_kind_merges() {
        let counter = SampleValue::Counter(1);
        let gauge = SampleValue::Gauge(GaugeAggregate::single(1.0, 1));
        assert_eq!(
            merge_sample(&counter, &gauge),
            Err(TimeseriesError::IncompatibleMerge)
        );
    }

    #[test]
    fn estimates_quantiles_via_linear_interpolation() {
        let empty = HistogramValue::new(vec![100, 500], vec![0, 0, 0], 0, 0).expect("empty");
        assert_eq!(estimate_quantile(&empty, 0.5), Ok(None));

        let hist = HistogramValue::new(vec![100, 500], vec![5, 5, 0], 2_000, 10).expect("hist");
        let p50 = estimate_quantile(&hist, 0.5).expect("ok").expect("some");
        assert!((p50 - 100.0).abs() < 1e-6);

        let p95 = estimate_quantile(&hist, 0.95).expect("ok").expect("some");
        assert!((p95 - 460.0).abs() < 1e-6);

        assert_eq!(
            estimate_quantile(&hist, 1.5),
            Err(TimeseriesError::InvalidQuantile)
        );
    }
}
