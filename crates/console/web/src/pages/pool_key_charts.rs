//! Page-local chart adapters for the pool-key usage detail.
//!
//! These mirror the geometry of [`crate::svg`] but with honest per-chart
//! units (requests/errors/ms rather than tokens) and multi-series line
//! rendering the shared helper does not cover. Consolidation candidate once
//! the token detail screen's needs are known — flagged in the module report.

use ocp_console_usecases::SeriesChart;
use sycamore::prelude::*;

use crate::components::{ChartKind, ChartSpec, uplot_palette};

/// Converts one aligned usecase chart into a columnar `uPlot` spec.
pub(crate) fn chart_spec(chart: &SeriesChart, kind: ChartKind) -> ChartSpec {
    let palette = uplot_palette();
    let labels: Vec<String> = chart.series.iter().map(|(name, _)| name.clone()).collect();
    let colors: Vec<String> = (0..labels.len())
        .map(|index| palette[index % palette.len()].to_owned())
        .collect();
    let timestamps: Vec<i64> = chart
        .timestamps_unix
        .iter()
        .map(|ts| i64::try_from(*ts).unwrap_or(0))
        .collect();
    let series = chart
        .series
        .iter()
        .map(|(_, values)| values.clone())
        .collect();
    ChartSpec {
        kind,
        sync: None,
        labels,
        colors,
        timestamps,
        series,
    }
}

fn color(index: usize) -> &'static str {
    match index % 6 {
        0 => "var(--series-1)",
        1 => "var(--series-2)",
        2 => "var(--series-3)",
        3 => "var(--series-4)",
        4 => "var(--accent)",
        _ => "var(--warn)",
    }
}

// Shared fallback-chart geometry: both fallbacks render into the same
// `1160x180` viewBox with a 150px baseline and 22px left origin, matching
// `crate::svg::stacked_bars`.
const ORIGIN_X: f64 = 22.0;
const BASELINE: f64 = 150.0;
const MAX_HEIGHT: f64 = 126.0;

/// Wraps fallback shapes in the shared svg scaffold with its baseline rule.
fn fallback_svg(shapes: Vec<View>, label: &str) -> View {
    let shapes = View::from(shapes);
    let label_attr = label.to_owned();
    view! {
        svg("viewBox"="0 0 1160 180", "role"="img", "aria-label"=label_attr) {
            (shapes)
            line(x1="16", y1="150.5", x2="1154", y2="150.5", stroke="var(--line-strong)", "stroke-width"="1") {}
        }
    }
}

/// Stacked-bars SVG fallback over arbitrary timestamp buckets.
///
/// Geometry copies `crate::svg::stacked_bars` (38px pitch, 24px bars);
/// tooltips carry the caller's unit so request/error charts never claim
/// tokens.
pub(crate) fn bars_fallback(chart: &SeriesChart, unit: &str, label: &str) -> View {
    fallback_svg(bar_shapes(chart, unit), label)
}

/// Builds the stacked-bar rects: ghost placeholders when no bucket carries
/// any value, otherwise per-series stacked segments scaled to the tallest
/// bucket total.
fn bar_shapes(chart: &SeriesChart, unit: &str) -> Vec<View> {
    const PITCH: f64 = 38.0;

    let count = chart.timestamps_unix.len();
    let totals: Vec<f64> = (0..count)
        .map(|bucket| {
            chart
                .series
                .iter()
                .filter_map(|(_, values)| values.get(bucket).copied().flatten())
                .sum()
        })
        .collect();
    let max_total = totals.iter().copied().fold(0.0_f64, f64::max);
    if max_total <= 0.0 {
        return (0..count.min(30))
            .map(|index| {
                let x = format!("{:.0}", ORIGIN_X + index as f64 * PITCH);
                view! {
                    rect(x=x, y="100", width="24", height="50", rx="2", fill="var(--series-1)", opacity=".12") {}
                }
            })
            .collect();
    }
    let scale = MAX_HEIGHT / max_total;
    let mut shapes = Vec::new();
    for bucket in 0..count {
        bucket_bar_shapes(chart, bucket, scale, unit, &mut shapes);
    }
    shapes
}

/// Appends the stacked rects of one bucket, bottom-up in series order.
fn bucket_bar_shapes(
    chart: &SeriesChart,
    bucket: usize,
    scale: f64,
    unit: &str,
    shapes: &mut Vec<View>,
) {
    const PITCH: f64 = 38.0;

    let mut y = BASELINE;
    for (series_index, (name, values)) in chart.series.iter().enumerate() {
        let Some(Some(value)) = values.get(bucket).copied() else {
            continue;
        };
        if value <= 0.0 {
            continue;
        }
        let height = (value * scale).max(2.0);
        y -= height;
        let x = format!("{:.0}", ORIGIN_X + bucket as f64 * PITCH);
        let y_text = format!("{y:.0}");
        let height_text = format!("{height:.0}");
        let fill = color(series_index);
        let title = format!("{name}: {value:.0} {unit}");
        shapes.push(view! {
            rect(x=x, y=y_text, width="24", height=height_text, rx="2", fill=fill) {
                title { (title) }
            }
        });
    }
}

/// Multi-series line-chart SVG fallback for quantile comparisons.
///
/// Simple linear scaling into the same `1160x180` viewBox; series stroke in
/// palette order, native `<title>` tooltips on point circles.
pub(crate) fn lines_fallback(chart: &SeriesChart, unit: &str, label: &str) -> View {
    fallback_svg(line_shapes(chart, unit), label)
}

/// Builds one polyline per series, linearly scaled to the global maximum.
fn line_shapes(chart: &SeriesChart, unit: &str) -> Vec<View> {
    let count = chart.timestamps_unix.len();
    let max_value = chart
        .series
        .iter()
        .flat_map(|(_, values)| values.iter().copied().flatten())
        .fold(0.0_f64, f64::max);
    if max_value <= 0.0 || count == 0 {
        return Vec::new();
    }
    chart
        .series
        .iter()
        .enumerate()
        .map(|(series_index, (name, values))| {
            series_polyline(series_index, name, values, count, max_value, unit)
        })
        .collect()
}

/// Builds the polyline for one series, skipping missing buckets.
fn series_polyline(
    series_index: usize,
    name: &str,
    values: &[Option<f64>],
    count: usize,
    max_value: f64,
    unit: &str,
) -> View {
    const WIDTH: f64 = 1_132.0;

    let step = if count > 1 {
        WIDTH / (count.saturating_sub(1)) as f64
    } else {
        0.0
    };
    let mut points = String::new();
    for (bucket, value) in values.iter().enumerate() {
        if let Some(value) = value {
            let x = ORIGIN_X + bucket as f64 * step;
            let y = BASELINE - (value / max_value) * MAX_HEIGHT;
            points.push_str(&format!("{x:.1},{y:.1} "));
        }
    }
    let stroke = color(series_index);
    let title = format!("{name} ({unit})");
    view! {
        polyline(points=points, fill="none", stroke=stroke, "stroke-width"="2") {
            title { (title) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    fn chart() -> SeriesChart {
        SeriesChart {
            timestamps_unix: vec![100, 200],
            series: vec![
                ("a".to_owned(), vec![Some(10.0), Some(20.0)]),
                ("b".to_owned(), vec![None, Some(5.0)]),
            ],
        }
    }

    #[test]
    fn bars_fallback_renders_units_and_ghosts() {
        let svg = ssr::render(|| bars_fallback(&chart(), "requests", "test"));
        assert!(svg.contains("a: 10 requests"), "case=honest unit: {svg}");
        assert!(svg.contains("viewBox=\"0 0 1160 180\""), "case=geometry");
        let empty = SeriesChart::default();
        let ghost = ssr::render(|| bars_fallback(&empty, "requests", "test"));
        assert!(ghost.contains("150.5"), "case=baseline only");
    }

    #[test]
    fn lines_fallback_renders_polylines() {
        let svg = ssr::render(|| lines_fallback(&chart(), "ms", "test"));
        assert!(
            svg.matches("<polyline").count() == 2,
            "case=per series: {svg}"
        );
    }
}
