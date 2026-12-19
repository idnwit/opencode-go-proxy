//! Primitives from the design-system component catalog.

use ocp_console_usecases::Period;
use sycamore::prelude::*;

/// Semantic status pill tones from the `.pill-*` catalog.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PillTone {
    Ok,
    Warn,
    Err,
    Dim,
    Info,
}

impl PillTone {
    fn class(self) -> &'static str {
        match self {
            Self::Ok => "fe-badge fe-badge--ok",
            Self::Warn => "fe-badge fe-badge--warn",
            Self::Err => "fe-badge fe-badge--err",
            Self::Dim => "fe-badge",
            Self::Info => "fe-badge fe-badge--info",
        }
    }
}

/// Props for [`StatusPill`].
#[derive(Props)]
pub(crate) struct StatusPillProps {
    tone: PillTone,
    #[prop(setter(into))]
    label: String,
}

/// Status pill (`status pill` catalog component).
#[component]
pub(crate) fn StatusPill(props: StatusPillProps) -> View {
    let class = props.tone.class();
    let label = props.label;
    view! {
        span(class=class) { (label) }
    }
}

/// Props for [`QuotaMeter`].
#[derive(Props)]
pub(crate) struct QuotaMeterProps {
    percent: u8,
}

/// Quota progress meter (`fe-meter` catalog component).
#[component]
pub(crate) fn QuotaMeter(props: QuotaMeterProps) -> View {
    let style = format!("--value:{}%", props.percent);
    let level = if props.percent >= 100 {
        "err"
    } else if props.percent >= 80 {
        "warn"
    } else {
        "ok"
    };
    view! {
        div(class="fe-meter", "data-level"=level) {
            div(class="fe-meter__track") {
                div(class="fe-meter__fill", style=style) {}
            }
        }
    }
}

/// Props for [`StatCard`].
#[derive(Props)]
pub(crate) struct StatCardProps {
    label: &'static str,
    #[prop(setter(into))]
    value: String,
    #[prop(default, setter(into))]
    sub: Option<String>,
    #[prop(default)]
    meter: Option<u8>,
    #[prop(default)]
    warn: bool,
    #[prop(default)]
    sub_mono: bool,
    #[prop(default)]
    sub_style: Option<&'static str>,
}

/// Stat card (`fe-stat` catalog component).
#[component]
pub(crate) fn StatCard(props: StatCardProps) -> View {
    let label = props.label;
    let value = props.value;
    let meter_view = match props.meter {
        Some(percent) => view! { QuotaMeter(percent=percent) },
        None => View::new(),
    };
    let trend = if props.warn { Some("bad") } else { None };
    let _ = props.sub_mono;
    let sub_style = props.sub_style;
    let has_sub = props.sub.is_some();
    let sub_text = props.sub.unwrap_or_default();
    view! {
        article(class="fe-stat") {
            div(class="fe-stat__label") { (label) }
            div(class="fe-stat__value") { (value) }
            (meter_view)
            if has_sub {
                div(class="fe-stat__delta", "data-trend"=trend, style=sub_style) { (sub_text) }
            }
        }
    }
}

/// Props for [`PeriodPills`].
#[derive(Props)]
pub(crate) struct PeriodPillsProps {
    active: Period,
    #[prop(setter(into))]
    base: String,
    /// Extra query text (without `&`) appended to every pill URL so sibling
    /// filters survive a period change; empty appends nothing.
    #[prop(default, setter(into))]
    extra_query: String,
}

/// Period selector filter bar (`fe-filterbar` + `fe-seg` catalog component).
#[component]
pub(crate) fn PeriodPills(props: PeriodPillsProps) -> View {
    let active = props.active;
    let base = props.base;
    let extra = if props.extra_query.is_empty() {
        String::new()
    } else {
        format!("&{}", props.extra_query)
    };
    let mut buttons = Vec::new();
    for period in Period::all() {
        let label = period.as_str();
        let pressed = if period == active { "true" } else { "false" };
        let url = format!("{base}?period={label}{extra}");
        let aria = format!("Filter period {label}");
        let text = label.to_owned();
        buttons.push(view! {
            button(
                r#type="button",
                "aria-pressed"=pressed,
                "hx-get"=url,
                "hx-target"="main",
                "hx-push-url"="true",
                "aria-label"=aria
            ) {
                (text)
            }
        });
    }
    view! {
        div(class="fe-filterbar") {
            div(class="fe-seg", role="group", "aria-label"="Period filter") {
                (buttons)
            }
        }
    }
}

/// Props for [`EmptyState`].
#[derive(Props)]
pub(crate) struct EmptyStateProps {
    #[prop(setter(into))]
    message: String,
    #[prop(default)]
    action: Option<View>,
}

/// Teaching empty state (`fe-empty` catalog component).
#[component]
pub(crate) fn EmptyState(props: EmptyStateProps) -> View {
    let message = props.message;
    let action_view = match props.action {
        Some(action) => view! { div(class="fe-btn-group") { (action) } },
        None => View::new(),
    };
    view! {
        div(class="fe-empty") {
            p(class="fe-empty__body") { (message) }
            (action_view)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    #[test]
    fn stat_card_renders_plain_warn_and_meter_variants() {
        let plain = ssr::render(|| view! { StatCard(label="Tokens", value="42") });
        assert!(plain.contains(r#"class="fe-stat""#), "case=plain: {plain}");
        assert!(
            plain.contains(r#"<div class="fe-stat__value">42</div>"#),
            "case=value: {plain}"
        );
        assert!(!plain.contains("fe-meter"), "case=no meter: {plain}");
        assert!(!plain.contains("fe-stat__delta"), "case=no sub: {plain}");

        let meter = ssr::render(|| {
            view! {
                StatCard(
                    label="Quota",
                    value="80%",
                    meter=80u8,
                    warn=true,
                    sub="tokens"
                )
            }
        });
        assert!(meter.contains(r#"class="fe-stat""#), "case=stat: {meter}");
        assert!(
            meter.contains(r#"class="fe-meter" data-level="warn""#),
            "case=meter: {meter}"
        );
        assert!(
            meter.contains(r#"style="--value:80%""#),
            "case=meter width: {meter}"
        );
        assert!(
            meter.contains(r#"<div class="fe-stat__delta" data-trend="bad">tokens</div>"#),
            "case=sub: {meter}"
        );
    }

    #[test]
    fn status_pills_map_tones_to_catalog_classes() {
        let cases = [
            (PillTone::Ok, "fe-badge fe-badge--ok"),
            (PillTone::Warn, "fe-badge fe-badge--warn"),
            (PillTone::Err, "fe-badge fe-badge--err"),
            (PillTone::Dim, "fe-badge"),
            (PillTone::Info, "fe-badge fe-badge--info"),
        ];
        for (tone, class) in cases {
            let html = ssr::render(move || view! { StatusPill(tone=tone, label="state") });
            assert!(
                html.contains(&format!(r#"<span class="{class}">state</span>"#)),
                "case={class}: {html}"
            );
        }
    }

    #[test]
    fn empty_state_renders_optional_action() {
        let plain = ssr::render(|| view! { EmptyState(message="nothing here") });
        assert!(plain.contains("fe-empty"), "case=class: {plain}");
        assert!(plain.contains("nothing here"), "case=message: {plain}");
        assert!(!plain.contains("button"), "case=no action: {plain}");

        let action = view! { button(class="fe-btn fe-btn--primary") { "Create" } };
        let with_action =
            ssr::render(move || view! { EmptyState(message="nothing here", action=action) });
        assert!(
            with_action.contains(r#"<div class="fe-btn-group"><button class="fe-btn fe-btn--primary">Create</button></div>"#),
            "case=action: {with_action}"
        );
    }

    #[test]
    fn period_pills_mark_active_and_use_base_url() {
        let html = ssr::render(|| view! { PeriodPills(active=Period::Days7, base="/admin/usage") });
        assert!(
            html.contains(r#"type="button" aria-pressed="true" hx-get="/admin/usage?period=7d""#),
            "case=active pill: {html}"
        );
        assert!(
            html.contains(r#"aria-pressed="false" hx-get="/admin/usage?period=MTD""#),
            "case=base url: {html}"
        );
        assert!(
            html.contains(r#"class="fe-seg" role="group" aria-label="Period filter""#),
            "case=group label: {html}"
        );
    }
}
