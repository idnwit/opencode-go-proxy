use crate::types::{GaugeAggregate, HistogramValue, Resolution, SampleValue, TimeseriesError};

const HOUR_SECS: u64 = 3_600;
const DAY_SECS: u64 = 86_400;
const DAYS_48H_SECS: u64 = 48 * HOUR_SECS;
const DAYS_90_SECS: u64 = 90 * DAY_SECS;
const DAYS_730_SECS: u64 = 730 * DAY_SECS;

/// Aligns a UTC Unix timestamp in seconds down to the start of its `Resolution` bucket.
pub fn align_bucket_start(unix_s: u64, resolution: Resolution) -> u64 {
    match resolution {
        Resolution::Minute => (unix_s / 60) * 60,
        Resolution::Hour => (unix_s / HOUR_SECS) * HOUR_SECS,
        Resolution::Day => (unix_s / DAY_SECS) * DAY_SECS,
        Resolution::Month => utc_month_start_secs(unix_s),
    }
}

/// Selects the finest resolution whose default retention fits `span_s`.
pub fn auto_resolution(span_s: u64) -> Resolution {
    if span_s <= DAYS_48H_SECS {
        Resolution::Minute
    } else if span_s <= DAYS_90_SECS {
        Resolution::Hour
    } else if span_s <= DAYS_730_SECS {
        Resolution::Day
    } else {
        Resolution::Month
    }
}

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

/// Howard Hinnant's civil-from-days / days-from-civil integer conversion for UTC month starts.
fn utc_month_start_secs(unix_s: u64) -> u64 {
    let days = (unix_s / DAY_SECS) as i64;
    let (year, month, _) = civil_from_days(days);
    let start_days = days_from_civil(year, month, 1);
    (start_days.max(0) as u64) * DAY_SECS
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let m = month as i64;
    let d = day as i64;
    let y = year - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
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
    fn aligns_month_buckets_including_leap_years() {
        // 2024-02-29 15:30:45 UTC -> 1709220645
        // 2024-02-01 00:00:00 UTC -> 1706745600
        assert_eq!(
            align_bucket_start(1_709_220_645, Resolution::Month),
            1_706_745_600
        );
        // 2024-03-01 00:00:00 UTC -> 1709251200
        assert_eq!(
            align_bucket_start(1_709_251_205, Resolution::Month),
            1_709_251_200
        );
        assert_eq!(align_bucket_start(125, Resolution::Minute), 120);
        assert_eq!(align_bucket_start(3_665, Resolution::Hour), 3_600);
        assert_eq!(align_bucket_start(90_000, Resolution::Day), 86_400);
    }

    #[test]
    fn auto_resolution_matches_retention_thresholds() {
        assert_eq!(auto_resolution(3_600), Resolution::Minute);
        assert_eq!(auto_resolution(48 * 3_600), Resolution::Minute);
        assert_eq!(auto_resolution(48 * 3_600 + 1), Resolution::Hour);
        assert_eq!(auto_resolution(90 * 86_400), Resolution::Hour);
        assert_eq!(auto_resolution(90 * 86_400 + 1), Resolution::Day);
        assert_eq!(auto_resolution(730 * 86_400), Resolution::Day);
        assert_eq!(auto_resolution(730 * 86_400 + 1), Resolution::Month);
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
