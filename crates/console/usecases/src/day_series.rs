//! Day-grain series helpers for the member dashboard: the padded day×model
//! rollup series and the honest pre-dual-write traffic fallback grid.

use std::collections::BTreeMap;

use ocp_kernel_metering::parse_utc_day_ms;
use ocp_storage_contract::UsageAggregate;

use crate::dashboard::{DAY_MS, DaySeriesRow};

/// Builds the padded ascending day series from day×model rollup rows.
pub(crate) fn day_series(rows: &[UsageAggregate], from_ms: u64, to_ms: u64) -> Vec<DaySeriesRow> {
    let mut by_day: BTreeMap<u64, BTreeMap<String, u64>> = BTreeMap::new();
    for row in rows {
        let Some((day_str, model_raw)) = row.group().split_once('|') else {
            continue;
        };
        let Some(day) = parse_utc_day_ms(day_str) else {
            continue;
        };
        let model = if model_raw.is_empty() {
            "unknown".to_owned()
        } else {
            model_raw.to_owned()
        };
        let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
        *by_day.entry(day).or_default().entry(model).or_insert(0) += tokens;
    }
    let mut result = Vec::new();
    let mut day = from_ms / DAY_MS * DAY_MS;
    while day < to_ms {
        let series_map = by_day.get(&day);
        let series: Vec<(String, u64)> = series_map
            .map(|map| map.iter().map(|(m, t)| (m.clone(), *t)).collect())
            .unwrap_or_default();
        result.push(DaySeriesRow {
            day_start_ms: day,
            total: series.iter().map(|(_, t)| *t).sum(),
            series,
        });
        day += DAY_MS;
    }
    result
}

/// Synthesizes the traffic merge grid from day×model rollup rows at day
/// granularity — the honest pre-dual-write fallback documented in `dashboard::assemble`.
pub(crate) fn rollup_fallback_grid(rows: &[UsageAggregate]) -> crate::traffic::ModelBuckets {
    let mut merged: crate::traffic::ModelBuckets = BTreeMap::new();
    for row in rows {
        let Some((day_str, model_raw)) = row.group().split_once('|') else {
            continue;
        };
        let Some(day_ms) = parse_utc_day_ms(day_str) else {
            continue;
        };
        let model = if model_raw.is_empty() {
            "unknown".to_owned()
        } else {
            model_raw.to_owned()
        };
        let tokens = row.input_tokens() + row.output_tokens() + row.cache_read_tokens();
        *merged
            .entry(model)
            .or_default()
            .entry(day_ms / 1_000)
            .or_insert(0.0) += tokens as f64;
    }
    merged
}
