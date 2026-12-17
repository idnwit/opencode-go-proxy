//! Server-rendered SVG charts copied from the design-system geometry.
//!
//! Bar charts render in a `viewBox="0 0 1160 180"` with 38px column pitch,
//! 24px bars, and a 150.5 baseline — the exact geometry of the sample pages.
//! Empty data renders ghost bars per the design catalog.

use ocp_console_usecases::DaySeriesRow;
use sycamore::prelude::*;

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

/// Empty ghost bars: uniform low-opacity columns teaching the shape.
fn ghost_bars(days: &[DaySeriesRow]) -> Vec<View> {
    let mut shapes = Vec::new();
    for (index, _day) in days.iter().enumerate().take(30) {
        let x = (ORIGIN_X + index * PITCH).to_string();
        let width = WIDTH.to_string();
        shapes.push(view! {
            rect(
                x=x,
                y="100",
                width=width,
                height="50",
                rx="2",
                fill="var(--series-1)",
                opacity=".12"
            ) {}
        });
    }
    shapes
}

fn series_color(color_index: usize) -> &'static str {
    match color_index {
        1 => "var(--series-1)",
        2 => "var(--series-2)",
        3 => "var(--series-3)",
        4 => "var(--series-4)",
        5 => "var(--accent)",
        _ => "var(--warn)",
    }
}

fn color_index(models: &[String], series_index: usize, model: &str) -> usize {
    models
        .iter()
        .position(|known| known == model)
        .map(|pos| pos % 6 + 1)
        .unwrap_or(series_index % 6 + 1)
}

fn stack_rect(x_value: usize, y: f64, height: f64, color_index: usize, title: String) -> View {
    let x_text = x_value.to_string();
    let width_text = WIDTH.to_string();
    let y_text = format!("{y:.0}");
    let height_text = format!("{height:.0}");
    let fill = series_color(color_index);
    view! {
        rect(
            x=x_text,
            y=y_text,
            width=width_text,
            height=height_text,
            rx="2",
            fill=fill
        ) {
            title { (title) }
        }
    }
}

fn axis_label(x_value: usize, day: &DaySeriesRow) -> View {
    let label_x = (x_value + WIDTH / 2).to_string();
    let text = crate::fmt::date_ms(day.day_start_ms);
    view! {
        text(
            x=label_x,
            y="169",
            "text-anchor"="middle",
            fill="var(--ink-faint)",
            "font-family"="IBM Plex Mono",
            "font-size"="10"
        ) { (text) }
    }
}

fn day_column(index: usize, day: &DaySeriesRow, models: &[String], scale: f64) -> Vec<View> {
    let x_value = ORIGIN_X + index * PITCH;
    let mut y = BASELINE;
    let mut shapes = Vec::new();
    for (series_index, (model, value)) in day.series.iter().enumerate() {
        if *value == 0 {
            continue;
        }
        let height = (*value as f64 * scale).max(2.0);
        y -= height;
        let color_index = color_index(models, series_index, model);
        let title = format!(
            "{}: {} tokens",
            crate::fmt::date_ms(day.day_start_ms),
            tokens(*value)
        );
        shapes.push(stack_rect(x_value, y, height, color_index, title));
    }
    if (index + 1).is_multiple_of(5) || index == 0 {
        shapes.push(axis_label(x_value, day));
    }
    shapes
}

/// Renders the usage-over-time stacked bar chart.
///
/// Series stack bottom-up in `--series-1..4`, `--accent`, `--warn` fixed order per model rank, tooltips
/// are native `<title>` elements, and the baseline is the only gridline.
pub(crate) fn stacked_bars(days: &[DaySeriesRow], models: &[String], label: &str) -> View {
    let max_total = days.iter().map(|day| day.total).max().unwrap_or(0);
    let shapes: Vec<View> = if max_total == 0 {
        ghost_bars(days)
    } else {
        let scale = MAX_HEIGHT / max_total as f64;
        days.iter()
            .enumerate()
            .flat_map(|(index, day)| day_column(index, day, models, scale))
            .collect()
    };
    let label_attr = label.to_owned();
    let shapes = View::from(shapes);
    view! {
        svg("viewBox"="0 0 1160 180", "role"="img", "aria-label"=label_attr) {
            (shapes)
            line(
                x1="16",
                y1="150.5",
                x2="1154",
                y2="150.5",
                stroke="var(--line-strong)",
                "stroke-width"="1"
            ) {}
        }
    }
}

/// Renders the request-volume histogram strip over 60 buckets.
///
/// Geometry copies `requests.html`: `viewBox="0 0 299 40"`, 5px pitch, 3px
/// bars, accent fill at 40% opacity. The label states honestly what the
/// buckets cover: the loaded history rows bucketed by minute-of-age across
/// the last hour, not a fleet-wide per-minute series.
pub(crate) fn histogram(bucket_counts: &[u64]) -> View {
    let max = bucket_counts.iter().copied().max().unwrap_or(0).max(1);
    let mut bars = Vec::new();
    for (index, count) in bucket_counts.iter().enumerate().take(60) {
        let height = ((*count as f64 / max as f64) * 38.0).max(1.0) as u32;
        let x = (index * 5).to_string();
        let y = (40 - height).to_string();
        let height = height.to_string();
        let title = format!("{count} requests");
        bars.push(view! {
            rect(
                x=x,
                y=y,
                width="3",
                height=height,
                fill="var(--accent)",
                opacity=".4"
            ) {
                title { (title) }
            }
        });
    }
    let bars = View::from(bars);
    view! {
        svg(
            "viewBox"="0 0 299 40",
            "preserveAspectRatio"="none",
            "role"="img",
            "aria-label"="Loaded requests per minute over the last hour",
            style="width:100%;height:40px;display:block"
        ) {
            (bars)
        }
    }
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
        let days = [day(0, 0, vec![])];
        let svg = crate::ssr::render(move || stacked_bars(&days, &[], "test"));
        assert!(svg.contains("opacity=\".12\""), "case=ghost bars");
        assert!(svg.contains("viewBox=\"0 0 1160 180\""), "case=geometry");
    }

    #[test]
    fn stacked_bars_render_series_and_titles() {
        let days = vec![day(1_708_560_000_000, 100, vec![("kimi-k3", 100)])];
        let models = vec!["kimi-k3".to_owned()];
        let svg = crate::ssr::render(move || stacked_bars(&days, &models, "test"));
        assert!(svg.contains("var(--series-1)"), "case=accent fill");
        assert!(svg.contains("<title>"), "case=native tooltips");
        assert!(
            svg.contains("stroke=\"var(--line-strong)\""),
            "case=baseline only gridline"
        );
    }

    #[test]
    fn histogram_renders_bucket_bars() {
        let buckets = [5, 10, 1];
        let svg = crate::ssr::render(move || histogram(&buckets));
        assert!(svg.matches("<rect").count() == 3, "case=one bar per bucket");
    }
}
