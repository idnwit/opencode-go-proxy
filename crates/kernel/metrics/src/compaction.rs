//! Pure compaction scheduling over the rolling retention ladder.
//!
//! A compaction pass executes `1m -> 5m -> 30m -> 1h -> 1d` over closed
//! buckets: for each rolling tier, every bucket whose start falls below the
//! tier's retention cutoff is merged into its parent bucket and pruned from
//! the fine tier. All scheduling decisions are pure functions of
//! `now_unix_s`, so the pass is deterministic and unit-testable without I/O.

use crate::resolution::{Resolution, retention_cutoff};

/// One scheduled compaction step: roll closed `source` buckets below
/// `cutoff_unix_s` up into `target`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompactionStep {
    /// Fine source resolution being compacted.
    pub source: Resolution,
    /// Coarse target resolution receiving merged samples.
    pub target: Resolution,
    /// Integer number of source buckets per target bucket.
    pub ratio: u64,
    /// Buckets with `bucket_start < cutoff_unix_s` are due.
    pub cutoff_unix_s: u64,
}

/// Plans the full compaction chain `1m -> 5m -> 30m -> 1h -> 1d` for a pass
/// executing at `now_unix_s`. Steps are ordered finest-first so a bucket
/// created by an earlier step can itself roll up within the same pass when it
/// falls outside the coarser tier's rolling window.
pub fn plan_compaction(now_unix_s: u64) -> Vec<CompactionStep> {
    let mut steps = Vec::with_capacity(4);
    let mut source = Resolution::Minute;
    while let Some(target) = source.next_coarser() {
        let ratio = target.ratio_to_parent().expect("non-minute tier has ratio");
        let cutoff_unix_s = retention_cutoff(now_unix_s, source).expect("rolling tier has cutoff");
        steps.push(CompactionStep {
            source,
            target,
            ratio,
            cutoff_unix_s,
        });
        source = target;
    }
    steps
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::merge::merge_sample;
    use crate::resolution::{align_bucket_start, bucket_due};
    use crate::types::SampleValue;

    #[test]
    fn plan_compaction_covers_the_full_chain() {
        let now = 1_700_000_000_u64;
        let steps = plan_compaction(now);
        assert_eq!(steps.len(), 4);
        let chain: Vec<(Resolution, Resolution, u64)> = steps
            .iter()
            .map(|step| (step.source, step.target, step.ratio))
            .collect();
        assert_eq!(
            chain,
            vec![
                (Resolution::Minute, Resolution::FiveMinutes, 5),
                (Resolution::FiveMinutes, Resolution::ThirtyMinutes, 6),
                (Resolution::ThirtyMinutes, Resolution::Hour, 2),
                (Resolution::Hour, Resolution::Day, 24),
            ]
        );
        // Ratios multiply to full coverage: 5*6*2*24 = 1440 minutes per day.
        assert_eq!(5 * 6 * 2 * 24, 1_440);
    }

    /// Pure in-memory compaction simulation over `(resolution, bucket, series)`
    /// keys, mirroring what storage backends orchestrate. Used to prove the
    /// rolling-retention bounds of the fixed tiers.
    struct SimStore {
        samples: BTreeMap<(Resolution, u64, String), SampleValue>,
    }

    impl SimStore {
        fn ingest(&mut self, series: &str, ts: u64, value: u64) {
            let bucket = align_bucket_start(ts, Resolution::Minute);
            let key = (Resolution::Minute, bucket, series.to_owned());
            let incoming = SampleValue::Counter(value);
            let merged = match self.samples.get(&key) {
                Some(existing) => merge_sample(existing, &incoming).expect("merge"),
                None => incoming,
            };
            self.samples.insert(key, merged);
        }

        fn compact_pass(&mut self, now_unix_s: u64) {
            for step in plan_compaction(now_unix_s) {
                let due: Vec<(u64, String)> = self
                    .samples
                    .keys()
                    .filter(|(res, bucket, _)| *res == step.source && *bucket < step.cutoff_unix_s)
                    .map(|(_, bucket, series)| (*bucket, series.clone()))
                    .collect();
                for (bucket, series) in due {
                    let fine_key = (step.source, bucket, series.clone());
                    let sample = self.samples.remove(&fine_key).expect("present");
                    let parent_bucket = align_bucket_start(bucket, step.target);
                    // Integer alignment: the parent bucket fully contains the child.
                    assert_eq!(parent_bucket % step.source.duration_secs(), 0);
                    let coarse_key = (step.target, parent_bucket, series);
                    let merged = match self.samples.get(&coarse_key) {
                        Some(existing) => merge_sample(existing, &sample).expect("merge"),
                        None => sample,
                    };
                    self.samples.insert(coarse_key, merged);
                }
            }
        }

        fn tier_len(&self, resolution: Resolution, series: &str) -> usize {
            self.samples
                .keys()
                .filter(|(res, _, s)| *res == resolution && s == series)
                .count()
        }
    }

    #[test]
    fn fixed_tiers_never_exceed_bucket_budget_after_compaction() {
        // Continuous traffic, one point per minute, over ~40 days with
        // compaction passes every 5 minutes of simulated time.
        let start = 1_700_000_000_u64;
        let end = start + 40 * 86_400;
        let mut store = SimStore {
            samples: BTreeMap::new(),
        };
        let mut ingest_ts = start;
        let mut now = start;
        while now <= end {
            while ingest_ts <= now {
                store.ingest("series-a", ingest_ts, 1);
                ingest_ts += 60;
            }
            store.compact_pass(now);
            for res in [
                Resolution::Minute,
                Resolution::FiveMinutes,
                Resolution::ThirtyMinutes,
                Resolution::Hour,
            ] {
                let budget = res.retention_buckets().expect("fixed tier") as usize;
                assert!(
                    store.tier_len(res, "series-a") <= budget,
                    "tier {} exceeded budget {} at now={}",
                    res.as_str(),
                    budget,
                    now
                );
            }
            now += 300;
        }
        // The hour tier covers the most recent 30 days, so after ~40 days of
        // traffic only the oldest ~10 days have cascaded into the
        // accumulating day tier.
        let day_points = store.tier_len(Resolution::Day, "series-a");
        assert!(day_points >= 8, "day tier accumulates, got {day_points}");
        assert!(day_points <= 13, "day tier upper bound, got {day_points}");
    }

    #[test]
    fn compaction_cascades_within_a_single_pass() {
        // Ingest one point 31 days in the past, then compact once: the point
        // must cascade through every tier into the accumulating day tier.
        let now = 1_700_000_000_u64;
        let old = now - 31 * 86_400;
        let mut store = SimStore {
            samples: BTreeMap::new(),
        };
        store.ingest("series-a", old, 7);
        store.compact_pass(now);
        assert_eq!(store.tier_len(Resolution::Minute, "series-a"), 0);
        assert_eq!(store.tier_len(Resolution::FiveMinutes, "series-a"), 0);
        assert_eq!(store.tier_len(Resolution::ThirtyMinutes, "series-a"), 0);
        assert_eq!(store.tier_len(Resolution::Hour, "series-a"), 0);
        assert_eq!(store.tier_len(Resolution::Day, "series-a"), 1);
    }

    #[test]
    fn open_buckets_are_never_compacted() {
        let now = 1_700_000_000_u64;
        let current_minute = align_bucket_start(now, Resolution::Minute);
        assert!(!bucket_due(current_minute, Resolution::Minute, now));
        // The 15th-previous minute bucket is exactly at the cutoff and stays.
        let cutoff = retention_cutoff(now, Resolution::Minute).expect("cutoff");
        assert!(!bucket_due(cutoff, Resolution::Minute, now));
        assert!(bucket_due(cutoff - 60, Resolution::Minute, now));
    }
}
