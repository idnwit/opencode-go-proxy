//! List, ranking, and compact meter components from the catalog.

use sycamore::prelude::*;

use super::primitives::EmptyState;

/// Tone used by the compact `.mini-meter` variants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum MeterTone {
    Ok,
    Warn,
    Err,
    Plain,
}

impl MeterTone {
    /// Member and team meters carry the `ok` class below 80%.
    pub(crate) fn from_percent(percent: u8) -> Self {
        if percent >= 100 {
            Self::Err
        } else if percent >= 80 {
            Self::Warn
        } else {
            Self::Ok
        }
    }

    /// Pool meters omit the class below 80%, matching the sample markup.
    pub(crate) fn pool(percent: u8) -> Self {
        if percent >= 100 {
            Self::Err
        } else if percent >= 80 {
            Self::Warn
        } else {
            Self::Plain
        }
    }

    fn class(self) -> &'static str {
        match self {
            Self::Ok => "mini-meter ok",
            Self::Warn => "mini-meter warn",
            Self::Err => "mini-meter err",
            Self::Plain => "mini-meter",
        }
    }
}

/// Props for [`MiniMeter`].
#[derive(Props)]
pub(crate) struct MiniMeterProps {
    percent: u8,
    #[prop(setter(into))]
    percent_text: String,
    #[prop(setter(into))]
    label: String,
    tone: MeterTone,
    #[prop(default)]
    width_style: Option<&'static str>,
}

/// Compact meter cell (`mini meter` catalog component).
#[component]
pub(crate) fn MiniMeter(props: MiniMeterProps) -> View {
    let class = props.tone.class();
    let width = format!("width:{}%", props.percent);
    let percent_text = props.percent_text;
    let label = props.label;
    let width_style = props.width_style;
    view! {
        div(class="month-top") {
            div(class=class, style=width_style) {
                span(style=width) {}
            }
            span(class="month-percent") { (percent_text) }
        }
        div(class="month-tokens") { (label) }
    }
}

/// Props for [`RankRow`].
#[derive(Props)]
pub(crate) struct RankRowProps {
    #[prop(setter(into))]
    label: String,
    percent: u8,
    color_index: u8,
}

/// One ranked-list row (`ranked list` catalog component).
#[component]
pub(crate) fn RankRow(props: RankRowProps) -> View {
    let label = props.label;
    let style = format!(
        "width:{}%;background:var(--chart-{})",
        props.percent, props.color_index
    );
    let percent_text = format!("{}%", props.percent);
    view! {
        div(class="rank-row") {
            div(class="rank-label") { (label) }
            div(class="rank-meter") { span(style=style) {} }
            div(class="rank-percent") { (percent_text) }
        }
    }
}

/// Props for [`RankList`].
#[derive(Props)]
pub(crate) struct RankListProps {
    rows: Vec<(String, u8)>,
    #[prop(setter(into))]
    empty_message: String,
}

/// Ranked list with its empty teaching state (`ranked list` catalog component).
#[component]
pub(crate) fn RankList(props: RankListProps) -> View {
    let empty_message = props.empty_message;
    let mut items = Vec::with_capacity(props.rows.len());
    for (index, (label, percent)) in props.rows.into_iter().enumerate() {
        let color_index = match index % 6 {
            0 => 1,
            1 => 2,
            2 => 3,
            3 => 4,
            4 => 5,
            _ => 6,
        };
        items.push(view! {
            RankRow(label=label, percent=percent, color_index=color_index)
        });
    }
    if items.is_empty() {
        view! { EmptyState(message=empty_message) }
    } else {
        View::from(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    #[test]
    fn mini_meter_tones_cover_thresholds_and_absent_dash() {
        let cases = [
            (0u8, "mini-meter ok"),
            (79, "mini-meter ok"),
            (80, "mini-meter warn"),
            (100, "mini-meter err"),
        ];
        for (percent, class) in cases {
            let html = ssr::render(move || {
                view! {
                    MiniMeter(
                        percent=percent,
                        percent_text=format!("{percent}%"),
                        label="used",
                        tone=MeterTone::from_percent(percent)
                    )
                }
            });
            assert!(
                html.contains(&format!(r#"<div class="{class}">"#)),
                "case={percent}: {html}"
            );
        }

        let absent = ssr::render(|| {
            view! {
                MiniMeter(
                    percent=0u8,
                    percent_text="—",
                    label="rst —",
                    tone=MeterTone::pool(0),
                    width_style="width:90px"
                )
            }
        });
        assert!(
            absent.contains(r#"<div class="mini-meter" style="width:90px">"#),
            "case=plain tone: {absent}"
        );
        assert!(
            absent.contains(r#"<span style="width:0%"></span>"#),
            "case=zero width: {absent}"
        );
        assert!(
            absent.contains(r#"<span class="month-percent">—</span>"#),
            "case=dash: {absent}"
        );
        assert!(
            absent.contains(r#"<div class="month-tokens">rst —</div>"#),
            "case=hint: {absent}"
        );
    }

    #[test]
    fn rank_list_renders_rows_and_empty_state() {
        let rows = ssr::render(|| {
            view! {
                RankList(
                    rows=vec![("kimi-k3".to_owned(), 60u8), ("glm-5".to_owned(), 40)],
                    empty_message="No usage."
                )
            }
        });
        assert_eq!(
            rows.matches(r#"class="rank-row""#).count(),
            2,
            "case=two rows: {rows}"
        );
        assert!(
            rows.contains(r#"width:60%;background:var(--chart-1)"#),
            "case=chart color: {rows}"
        );
        assert!(
            rows.contains(r#"width:40%;background:var(--chart-2)"#),
            "case=next color: {rows}"
        );
        assert!(!rows.contains("empty-state"), "case=no empty: {rows}");

        let empty = ssr::render(|| {
            view! {
                RankList(rows=Vec::<(String, u8)>::new(), empty_message="No usage.")
            }
        });
        assert!(
            empty.contains(r#"<div class="empty-state"><p>No usage.</p></div>"#),
            "case=empty: {empty}"
        );
    }
}
