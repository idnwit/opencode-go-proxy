//! Resolution-ladder union queries shared by every usage screen.
//!
//! The rolling retention ladder of `docs/specs/core/07-timeseries-metrics.md`
//! *moves* data upward as it ages: the `1m` tier holds only the last ~15m,
//! `5m` the last hour, `30m` the last day, `1h` the last 30 days. A
//! single-tier scan at the span-selected resolution therefore misses
//! everything younger than that tier's compaction horizon — a cascading hole,
//! not just a trailing-24h one.
//!
//! The correct read is a union: query every tier finer-or-equal to the
//! auto-selected resolution and merge. This never double-counts because
//! compaction prunes what it rolls up (each datum lives in exactly one tier
//! at a time, and the roll-up plus prune commit atomically), and integer
//! compaction ratios (5:1, 6:1, 2:1, 24:1) mean every fine bucket lands
//! whole inside its coarse parent bucket.

use std::collections::BTreeMap;

use ocp_metrics_engine::{
    Aggregation, LabelMatcher, MetricName, RangeQuery, Resolution, TimeSeriesStream,
    align_bucket_start, auto_resolution,
};
use ocp_storage_contract::TimeSeriesStore;

use crate::ConsoleError;

/// Every ladder tier finer-or-equal to the span's auto-selected resolution,
/// coarsest-first so the finest (most precise) points merge last.
pub(crate) fn ladder_tiers(span_unix_s: u64) -> Vec<Resolution> {
    let auto = auto_resolution(span_unix_s);
    let mut tiers: Vec<Resolution> = Resolution::ALL
        .iter()
        .copied()
        .filter(|tier| tier.duration_secs() <= auto.duration_secs())
        .collect();
    tiers.sort_by_key(|tier| std::cmp::Reverse(tier.duration_secs()));
    tiers
}

/// The auto-selected resolution for a span — the grid union queries align to.
pub(crate) fn span_resolution(span_unix_s: u64) -> Resolution {
    auto_resolution(span_unix_s)
}

fn label_key(stream: &TimeSeriesStream) -> String {
    stream
        .labels
        .iter()
        .map(|label| format!("{}={}", label.key(), label.value()))
        .collect::<Vec<_>>()
        .join("|")
}

/// Merges per-tier points of one label set.
///
/// Additive reductions (`Sum`, `Rate` — counter-kind only) regrid onto the
/// span-resolution bucket grid by summation: every fine bucket lands whole
/// inside its coarse parent, so the sum is exact. Distributional reductions
/// (`Quantile`, `Avg`, `Min`, `Max`) cannot be regridded without the
/// underlying samples — a quantile of quantiles is not a quantile — so their
/// points concatenate at native timestamps: every point stays a truthful
/// aggregate of its own bucket, finer near the present and coarser with age,
/// and tier disjointness still guarantees no double counting.
fn merge_tier_points(
    streams: &mut Vec<TimeSeriesStream>,
    metric: &MetricName,
    tier_streams: Vec<TimeSeriesStream>,
    grid: Resolution,
    additive: bool,
) {
    for stream in tier_streams {
        let key = label_key(&stream);
        let index = match streams.iter().position(|s| label_key(s) == key) {
            Some(index) => index,
            None => {
                streams.push(TimeSeriesStream {
                    metric: metric.clone(),
                    labels: stream.labels.clone(),
                    points: Vec::new(),
                });
                streams.len() - 1
            }
        };
        let target = &mut streams[index];
        if additive {
            let mut regridded: BTreeMap<u64, f64> = target
                .points
                .iter()
                .map(|point| (point.timestamp_unix_s, point.value))
                .collect();
            for point in &stream.points {
                let coarse = align_bucket_start(point.timestamp_unix_s, grid);
                *regridded.entry(coarse).or_insert(0.0) += point.value;
            }
            target.points = regridded
                .into_iter()
                .map(|(timestamp_unix_s, value)| ocp_metrics_engine::DataPoint {
                    timestamp_unix_s,
                    value,
                })
                .collect();
        } else {
            target.points.extend(stream.points);
            target.points.sort_by_key(|point| point.timestamp_unix_s);
            target.points.dedup_by_key(|point| point.timestamp_unix_s);
        }
    }
}

/// Runs one metric query as a union across every ladder tier finer-or-equal
/// to the span's auto-selected resolution, returning merged streams keyed by
/// the projected label set.
///
/// The merge algebra derives from the aggregation itself: counter
/// `Sum`/`Rate` reductions regrid exactly, quantile/gauge reductions keep
/// truthful per-bucket points at native timestamps.
pub(crate) async fn union_range_query<T: TimeSeriesStore>(
    ts: &T,
    metric: &str,
    matchers: Vec<LabelMatcher>,
    from_unix_s: u64,
    to_unix_s: u64,
    group_by: &[&str],
    aggregation: Aggregation,
) -> Result<Vec<TimeSeriesStream>, ConsoleError> {
    let additive = matches!(aggregation, Aggregation::Sum | Aggregation::Rate);
    let metric_name = MetricName::new(metric).map_err(|_| ConsoleError::Backend)?;
    let span = to_unix_s.saturating_sub(from_unix_s);
    let grid = span_resolution(span);
    let group: Vec<String> = group_by.iter().map(|key| (*key).to_owned()).collect();
    let mut streams: Vec<TimeSeriesStream> = Vec::new();
    for tier in ladder_tiers(span) {
        let range = RangeQuery::new(
            metric_name.clone(),
            matchers.clone(),
            from_unix_s,
            to_unix_s,
            Some(tier),
            group.clone(),
            aggregation,
        )
        .map_err(|_| ConsoleError::Backend)?;
        let tier_streams = ts
            .query_range(&range)
            .await
            .map_err(|_| ConsoleError::Backend)?;
        merge_tier_points(&mut streams, &metric_name, tier_streams, grid, additive);
    }
    Ok(streams)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ladder_tiers_cascade_finer_or_equal_to_auto() {
        // 7d span -> auto 1h -> union of every finer tier plus 1h itself.
        let tiers = ladder_tiers(7 * 86_400);
        assert_eq!(
            tiers,
            vec![
                Resolution::Hour,
                Resolution::ThirtyMinutes,
                Resolution::FiveMinutes,
                Resolution::Minute,
            ]
        );
        // 24h span -> auto 30m -> no 1h scan at all.
        let tiers = ladder_tiers(86_400);
        assert_eq!(
            tiers,
            vec![
                Resolution::ThirtyMinutes,
                Resolution::FiveMinutes,
                Resolution::Minute,
            ]
        );
        // 15m span -> auto 1m -> the raw tier alone.
        assert_eq!(ladder_tiers(900), vec![Resolution::Minute]);
        // 40d span -> auto 1d -> the whole ladder, including 1h for data
        // that has not aged out of the 30-day 1h coverage yet.
        assert_eq!(ladder_tiers(40 * 86_400).len(), 5);
    }
}
