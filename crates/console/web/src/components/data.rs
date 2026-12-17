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

    fn data_level(self) -> Option<&'static str> {
        match self {
            Self::Ok => Some("ok"),
            Self::Warn => Some("warn"),
            Self::Err => Some("err"),
            Self::Plain => None,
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

/// Compact meter cell (`fe-meter` catalog component).
#[component]
pub(crate) fn MiniMeter(props: MiniMeterProps) -> View {
    let level = props.tone.data_level();
    let fill_style = format!("--value:{}%", props.percent);
    let percent_text = props.percent_text;
    let label = props.label;
    let width_style = props.width_style;
    view! {
        div(class="fe-meter", "data-level"=level, style=width_style) {
            div(class="fe-meter__row") {
                span { (label) }
                span { (percent_text) }
            }
            div(class="fe-meter__track") {
                div(class="fe-meter__fill", style=fill_style) {}
            }
        }
    }
}

fn series_color(color_index: u8) -> &'static str {
    match color_index {
        1 => "var(--series-1)",
        2 => "var(--series-2)",
        3 => "var(--series-3)",
        4 => "var(--series-4)",
        5 => "var(--accent)",
        _ => "var(--warn)",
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

/// One ranked-list row (`fe-meter` catalog component).
#[component]
pub(crate) fn RankRow(props: RankRowProps) -> View {
    let label = props.label;
    let color = series_color(props.color_index);
    let style = format!("--value:{}%;background:{color}", props.percent);
    let percent_text = format!("{}%", props.percent);
    view! {
        div(class="fe-meter") {
            div(class="fe-meter__row") {
                span { (label) }
                span { (percent_text) }
            }
            div(class="fe-meter__track") {
                div(class="fe-meter__fill", style=style) {}
            }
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
        let items = View::from(items);
        view! {
            div(class="fe-stack") {
                (items)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    #[test]
    fn mini_meter_tones_cover_thresholds_and_absent_dash() {
        let cases = [
            (0u8, r#"data-level="ok""#),
            (79, r#"data-level="ok""#),
            (80, r#"data-level="warn""#),
            (100, r#"data-level="err""#),
        ];
        for (percent, attr) in cases {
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
                html.contains(r#"class="fe-meter""#) && html.contains(attr),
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
            absent.contains(r#"<div class="fe-meter" style="width:90px">"#),
            "case=plain tone: {absent}"
        );
        assert!(
            absent.contains(r#"<div class="fe-meter__fill" style="--value:0%"></div>"#),
            "case=zero value: {absent}"
        );
        assert!(
            absent.contains(r#"<div class="fe-meter__row"><span>rst —</span><span>—</span></div>"#),
            "case=row labels: {absent}"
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
            rows.matches(r#"class="fe-meter""#).count(),
            2,
            "case=two rows: {rows}"
        );
        assert!(
            rows.contains(r#"--value:60%;background:var(--series-1)"#),
            "case=series color: {rows}"
        );
        assert!(
            rows.contains(r#"--value:40%;background:var(--series-2)"#),
            "case=next color: {rows}"
        );
        assert!(!rows.contains("fe-empty"), "case=no empty: {rows}");

        let empty = ssr::render(|| {
            view! {
                RankList(rows=Vec::<(String, u8)>::new(), empty_message="No usage.")
            }
        });
        assert!(
            empty
                .contains(r#"<div class="fe-empty"><p class="fe-empty__body">No usage.</p></div>"#),
            "case=empty: {empty}"
        );
    }
}
