//! Server-rendered SVG charts copied from the design-system geometry.
//!
//! Bar charts render in a `viewBox="0 0 1160 180"` with 38px column pitch,
//! 24px bars, and a 150.5 baseline — the exact geometry of the sample pages.
//! Empty data renders ghost bars per the design catalog.

use ocp_console_usecases::DaySeriesRow;

use crate::escape::esc;
use crate::fmt::tokens;

/// Column pitch in px between day bars in the sample charts.
const PITCH: usize = 38;
/// Left offset of the first bar.
const ORIGIN_X: usize = 22;
/// Bar width.
const WIDTH: usize = 24;
/// Baseline y coordinate.
const BASELINE: f64 = 150.0;
/// Maximum series height in px.
const MAX_HEIGHT: f64 = 126.0;

/// Renders the usage-over-time stacked bar chart.
///
/// Series stack bottom-up in `--chart-1..6` fixed order per model rank, tooltips
/// are native `<title>` elements, and the baseline is the only gridline.
pub(crate) fn stacked_bars(days: &[DaySeriesRow], models: &[String], label: &str) -> String {
    let mut svg = format!(
        r#"<svg viewBox="0 0 1160 180" role="img" aria-label="{}">"#,
        esc(label)
    );
    let max_total = days.iter().map(|day| day.total).max().unwrap_or(0);
    if max_total == 0 {
        // Empty ghost bars: uniform low-opacity columns teaching the shape.
        for (index, _day) in days.iter().enumerate().take(30) {
            let x = ORIGIN_X + index * PITCH;
            svg.push_str(&format!(
                r#"<rect x="{x}" y="100" width="{WIDTH}" height="50" rx="2" fill="var(--chart-1)" opacity=".12"></rect>"#
            ));
        }
    } else {
        for (index, day) in days.iter().enumerate() {
            let x = ORIGIN_X + index * PITCH;
            let scale = MAX_HEIGHT / max_total as f64;
            let mut y = BASELINE;
            for (series_index, (model, value)) in day.series.iter().enumerate() {
                if *value == 0 {
                    continue;
                }
                let height = (*value as f64 * scale).max(2.0);
                y -= height;
                let color_index = models
                    .iter()
                    .position(|known| known == model)
                    .map(|pos| pos % 6 + 1)
                    .unwrap_or(series_index % 6 + 1);
                let title = format!(
                    "{}: {} tokens",
                    crate::fmt::date_ms(day.day_start_ms),
                    tokens(*value)
                );
                svg.push_str(&format!(
                    r#"<rect x="{x}" y="{y:.0}" width="{WIDTH}" height="{height:.0}" rx="2" fill="var(--chart-{color_index})"><title>{}</title></rect>"#,
                    esc(&title)
                ));
            }
            if (index + 1) % 5 == 0 || index == 0 {
                let label_x = x + WIDTH / 2;
                let text = crate::fmt::date_ms(day.day_start_ms);
                svg.push_str(&format!(
                    r#"<text x="{label_x}" y="169" text-anchor="middle" fill="var(--text-faint)" font-family="IBM Plex Mono" font-size="10">{text}</text>"#
                ));
            }
        }
    }
    svg.push_str(
        r#"<line x1="16" y1="150.5" x2="1154" y2="150.5" stroke="var(--border-strong)" stroke-width="1"/></svg>"#,
    );
    svg
}

/// Renders the request-volume histogram strip over 60 buckets.
///
/// Geometry copies `requests.html`: `viewBox="0 0 299 40"`, 5px pitch, 3px
/// bars, accent fill at 40% opacity. The label states honestly what the
/// buckets cover: the loaded history rows bucketed by minute-of-age across
/// the last hour, not a fleet-wide per-minute series.
pub(crate) fn histogram(bucket_counts: &[u64]) -> String {
    let max = bucket_counts.iter().copied().max().unwrap_or(0).max(1);
    let mut svg = String::from(
        r#"<svg viewBox="0 0 299 40" preserveAspectRatio="none" role="img" aria-label="Loaded requests per minute over the last hour" style="width:100%;height:40px;display:block">"#,
    );
    for (index, count) in bucket_counts.iter().enumerate().take(60) {
        let height = ((*count as f64 / max as f64) * 38.0).max(1.0) as u32;
        let x = index * 5;
        let y = 40 - height;
        svg.push_str(&format!(
            r#"<rect x="{x}" y="{y}" width="3" height="{height}" fill="var(--accent)" opacity=".4"><title>{count} requests</title></rect>"#
        ));
    }
    svg.push_str("</svg>");
    svg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(ms: u64, total: u64, series: Vec<(&str, u64)>) -> DaySeriesRow {
        DaySeriesRow {
            day_start_ms: ms,
            series: series.iter().map(|(m, v)| ((*m).to_owned(), *v)).collect(),
            total,
        }
    }

    #[test]
    fn empty_data_renders_ghost_bars() {
        let svg = stacked_bars(&[day(0, 0, vec![])], &[], "test");
        assert!(svg.contains("opacity=\".12\""), "case=ghost bars");
        assert!(svg.contains("viewBox=\"0 0 1160 180\""), "case=geometry");
    }

    #[test]
    fn stacked_bars_render_series_and_titles() {
        let days = vec![day(1_708_560_000_000, 100, vec![("kimi-k3", 100)])];
        let svg = stacked_bars(&days, &["kimi-k3".to_owned()], "test");
        assert!(svg.contains("var(--chart-1)"), "case=accent fill");
        assert!(svg.contains("<title>"), "case=native tooltips");
        assert!(
            svg.contains("stroke=\"var(--border-strong)\""),
            "case=baseline only gridline"
        );
    }

    #[test]
    fn histogram_renders_bucket_bars() {
        let svg = &histogram(&[5, 10, 1]);
        assert!(svg.matches("<rect").count() == 3, "case=one bar per bucket");
    }
}
