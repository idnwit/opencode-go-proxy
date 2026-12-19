//! Rolling-retention resolution ladder: `1m -> 5m -> 30m -> 1h -> 1d`.
//!
//! Implements `docs/specs/core/07-timeseries-metrics.md`: every tier except
//! `1d` holds a fixed number of buckets per series, so per-series storage is
//! constant regardless of traffic or age. Compaction ratios are integer-aligned
//! (5:1, 6:1, 2:1, 24:1), so every coarse bucket boundary coincides with fine
//! bucket boundaries and compaction never splits a source bucket.

/// Time-series compaction window resolution.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Resolution {
    /// 1-minute buckets, holds at most 15 per series (covers `<= 15m`).
    Minute,
    /// 5-minute buckets, holds at most 12 per series (covers `<= 1h`).
    FiveMinutes,
    /// 30-minute buckets, holds at most 48 per series (covers `<= 24h`).
    ThirtyMinutes,
    /// 1-hour buckets, holds at most 720 per series (covers `<= 30d`).
    Hour,
    /// 1-day (UTC) buckets, accumulating without bound.
    Day,
}

impl Resolution {
    /// All resolutions ordered finest to coarsest.
    pub const ALL: [Self; 5] = [
        Self::Minute,
        Self::FiveMinutes,
        Self::ThirtyMinutes,
        Self::Hour,
        Self::Day,
    ];

    /// Wire/storage identifier (`1m`, `5m`, `30m`, `1h`, `1d`).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minute => "1m",
            Self::FiveMinutes => "5m",
            Self::ThirtyMinutes => "30m",
            Self::Hour => "1h",
            Self::Day => "1d",
        }
    }

    /// Parses a wire/storage identifier back into a resolution.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "1m" => Some(Self::Minute),
            "5m" => Some(Self::FiveMinutes),
            "30m" => Some(Self::ThirtyMinutes),
            "1h" => Some(Self::Hour),
            "1d" => Some(Self::Day),
            _ => None,
        }
    }

    /// Exact bucket duration in seconds (all tiers are fixed-width UTC).
    pub fn duration_secs(self) -> u64 {
        match self {
            Self::Minute => 60,
            Self::FiveMinutes => 300,
            Self::ThirtyMinutes => 1_800,
            Self::Hour => 3_600,
            Self::Day => 86_400,
        }
    }

    /// Next coarser compaction target, or `None` at `Day`.
    pub fn next_coarser(self) -> Option<Self> {
        match self {
            Self::Minute => Some(Self::FiveMinutes),
            Self::FiveMinutes => Some(Self::ThirtyMinutes),
            Self::ThirtyMinutes => Some(Self::Hour),
            Self::Hour => Some(Self::Day),
            Self::Day => None,
        }
    }

    /// Integer ratio of source buckets per parent bucket on compaction
    /// (`None` at `Minute`, the raw ingest tier).
    pub fn ratio_to_parent(self) -> Option<u64> {
        match self {
            Self::Minute => None,
            Self::FiveMinutes => Some(5),
            Self::ThirtyMinutes => Some(6),
            Self::Hour => Some(2),
            Self::Day => Some(24),
        }
    }

    /// Fixed bucket budget per series for rolling tiers; `None` for the
    /// accumulating `Day` tier.
    pub fn retention_buckets(self) -> Option<u64> {
        match self {
            Self::Minute => Some(15),
            Self::FiveMinutes => Some(12),
            Self::ThirtyMinutes => Some(48),
            Self::Hour => Some(720),
            Self::Day => None,
        }
    }

    /// Age span covered by this tier (`retention_buckets * duration`), or
    /// `None` for the unlimited `Day` tier.
    pub fn coverage_secs(self) -> Option<u64> {
        self.retention_buckets()
            .map(|buckets| buckets * self.duration_secs())
    }
}

/// Aligns a UTC Unix timestamp in seconds down to the start of its bucket.
pub fn align_bucket_start(unix_s: u64, resolution: Resolution) -> u64 {
    let width = resolution.duration_secs();
    (unix_s / width) * width
}

/// End (exclusive) of the bucket containing `bucket_start` at `resolution`.
pub fn bucket_end_unix_s(bucket_start: u64, resolution: Resolution) -> u64 {
    bucket_start.saturating_add(resolution.duration_secs())
}

/// Selects the finest resolution covering the whole `span_s` per the query
/// contract: `<= 15m -> 1m`, `<= 1h -> 5m`, `<= 24h -> 30m`, `<= 30d -> 1h`,
/// otherwise `1d`.
pub fn auto_resolution(span_s: u64) -> Resolution {
    if span_s <= 15 * 60 {
        Resolution::Minute
    } else if span_s <= 3_600 {
        Resolution::FiveMinutes
    } else if span_s <= 86_400 {
        Resolution::ThirtyMinutes
    } else if span_s <= 30 * 86_400 {
        Resolution::Hour
    } else {
        Resolution::Day
    }
}

/// Bucket-start cutoff for compaction of a rolling tier at time `now_unix_s`:
/// buckets whose start is strictly below the cutoff are due for compaction
/// into the parent tier. Returns `None` for the accumulating `Day` tier.
///
/// The cutoff is `align(now) - (retention_buckets - 1) * duration`, so after
/// compaction the tier holds at most exactly `retention_buckets` buckets per
/// series: the currently open bucket plus the preceding closed ones that
/// still fall inside the rolling window.
pub fn retention_cutoff(now_unix_s: u64, resolution: Resolution) -> Option<u64> {
    let buckets = resolution.retention_buckets()?;
    let width = resolution.duration_secs();
    let current_start = align_bucket_start(now_unix_s, resolution);
    Some(current_start.saturating_sub((buckets - 1) * width))
}

/// Whether the bucket starting at `bucket_start` is due for compaction out of
/// `resolution` at time `now_unix_s`.
pub fn bucket_due(bucket_start: u64, resolution: Resolution, now_unix_s: u64) -> bool {
    match retention_cutoff(now_unix_s, resolution) {
        Some(cutoff) => bucket_start < cutoff,
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bucket_widths_and_identifiers_match_spec() {
        assert_eq!(Resolution::Minute.duration_secs(), 60);
        assert_eq!(Resolution::FiveMinutes.duration_secs(), 300);
        assert_eq!(Resolution::ThirtyMinutes.duration_secs(), 1_800);
        assert_eq!(Resolution::Hour.duration_secs(), 3_600);
        assert_eq!(Resolution::Day.duration_secs(), 86_400);
        for res in Resolution::ALL {
            assert_eq!(Resolution::parse(res.as_str()), Some(res));
        }
    }

    #[test]
    fn compaction_ratios_are_integer_aligned() {
        assert_eq!(Resolution::FiveMinutes.ratio_to_parent(), Some(5));
        assert_eq!(Resolution::ThirtyMinutes.ratio_to_parent(), Some(6));
        assert_eq!(Resolution::Hour.ratio_to_parent(), Some(2));
        assert_eq!(Resolution::Day.ratio_to_parent(), Some(24));
        // Every parent width is an integer multiple of its child width.
        for child in [
            Resolution::Minute,
            Resolution::FiveMinutes,
            Resolution::ThirtyMinutes,
            Resolution::Hour,
        ] {
            let parent = child.next_coarser().expect("has parent");
            let ratio = parent.ratio_to_parent().expect("parent ratio");
            assert_eq!(parent.duration_secs(), child.duration_secs() * ratio);
        }
    }

    #[test]
    fn coarse_boundaries_coincide_with_fine_boundaries() {
        // For every ladder pair, every coarse bucket boundary is also a fine
        // bucket boundary: compaction never splits a source bucket.
        for child in [
            Resolution::Minute,
            Resolution::FiveMinutes,
            Resolution::ThirtyMinutes,
            Resolution::Hour,
        ] {
            let parent = child.next_coarser().expect("has parent");
            for coarse_start in [0, 86_400, 1_704_067_200, 1_735_545_600] {
                let aligned = align_bucket_start(coarse_start, parent);
                assert_eq!(aligned % child.duration_secs(), 0);
                assert_eq!(align_bucket_start(aligned, child), aligned);
            }
        }
    }

    #[test]
    fn aligns_buckets_to_width() {
        assert_eq!(align_bucket_start(125, Resolution::Minute), 120);
        assert_eq!(align_bucket_start(1_000, Resolution::FiveMinutes), 900);
        assert_eq!(align_bucket_start(4_000, Resolution::ThirtyMinutes), 3_600);
        assert_eq!(align_bucket_start(3_665, Resolution::Hour), 3_600);
        assert_eq!(align_bucket_start(90_000, Resolution::Day), 86_400);
        assert_eq!(bucket_end_unix_s(120, Resolution::Minute), 180);
    }

    #[test]
    fn auto_resolution_matches_query_contract() {
        assert_eq!(auto_resolution(60), Resolution::Minute);
        assert_eq!(auto_resolution(15 * 60), Resolution::Minute);
        assert_eq!(auto_resolution(15 * 60 + 1), Resolution::FiveMinutes);
        assert_eq!(auto_resolution(3_600), Resolution::FiveMinutes);
        assert_eq!(auto_resolution(3_601), Resolution::ThirtyMinutes);
        assert_eq!(auto_resolution(86_400), Resolution::ThirtyMinutes);
        assert_eq!(auto_resolution(86_401), Resolution::Hour);
        assert_eq!(auto_resolution(30 * 86_400), Resolution::Hour);
        assert_eq!(auto_resolution(30 * 86_400 + 1), Resolution::Day);
    }

    #[test]
    fn retention_cutoff_bounds_fixed_tiers() {
        // At an exact boundary `now`, the 1m tier keeps exactly 15 buckets:
        // the open one plus 14 closed predecessors.
        let now = 1_700_000_800_u64; // not minute-aligned
        let cutoff = retention_cutoff(now, Resolution::Minute).expect("cutoff");
        let current = align_bucket_start(now, Resolution::Minute);
        assert_eq!(current - cutoff, 14 * 60);
        assert!(bucket_due(cutoff - 60, Resolution::Minute, now));
        assert!(!bucket_due(cutoff, Resolution::Minute, now));
        // Day never compacts out.
        assert_eq!(retention_cutoff(now, Resolution::Day), None);
    }
}
