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
            Self::Ok => "pill pill-ok",
            Self::Warn => "pill pill-warn",
            Self::Err => "pill pill-err",
            Self::Dim => "pill pill-dim",
            Self::Info => "pill pill-info",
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

/// Quota progress meter (`quota meter` catalog component).
#[component]
pub(crate) fn QuotaMeter(props: QuotaMeterProps) -> View {
    let style = format!("width:{}%", props.percent);
    view! {
        div(class="quota-meter") {
            span(style=style) {}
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

/// Stat card (`stat card` catalog component).
#[component]
pub(crate) fn StatCard(props: StatCardProps) -> View {
    let class = if props.warn {
        "stat-card warn-accent"
    } else {
        "stat-card"
    };
    let label = props.label;
    let value = props.value;
    let meter_view = match props.meter {
        Some(percent) => view! { QuotaMeter(percent=percent) },
        None => View::new(),
    };
    let sub_class = if props.sub_mono {
        "stat-sub mono"
    } else {
        "stat-sub"
    };
    let sub_style = props.sub_style;
    let has_sub = props.sub.is_some();
    let sub_text = props.sub.unwrap_or_default();
    view! {
        article(class=class) {
            div(class="stat-label") { (label) }
            div { span(class="stat-value") { (value) } }
            (meter_view)
            if has_sub {
                div(class=sub_class, style=sub_style) { (sub_text) }
            }
        }
    }
}

/// Props for [`PeriodPills`].
#[derive(Props)]
pub(crate) struct PeriodPillsProps {
    active: Period,
    base: &'static str,
}

/// Period selector filter bar (`filter bar + period pills` catalog component).
#[component]
pub(crate) fn PeriodPills(props: PeriodPillsProps) -> View {
    let active = props.active;
    let base = props.base;
    let mut buttons = Vec::new();
    for period in Period::all() {
        let label = period.as_str();
        let class = if period == active {
            "pill-option active"
        } else {
            "pill-option"
        };
        let url = format!("{base}?period={label}");
        let aria = format!("Filter period {label}");
        let text = label.to_owned();
        buttons.push(view! {
            button(class=class, r#type="button", "hx-get"=url, "hx-target"="main", "aria-label"=aria) {
                (text)
            }
        });
    }
    view! {
        div(class="filter-bar") {
            div(class="pill-group", role="group", "aria-label"="Period filter") {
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

/// Teaching empty state (`empty state` catalog component).
#[component]
pub(crate) fn EmptyState(props: EmptyStateProps) -> View {
    let message = props.message;
    let action = props.action.unwrap_or_default();
    view! {
        div(class="empty-state") {
            p { (message) }
            (action)
        }
    }
}

/// Renders one `<p class="dim">` notice for handler error fragments.
pub(crate) fn dim_note(message: &'static str) -> String {
    crate::ssr::render(move || {
        view! {
            p(class="dim") { (message) }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    #[test]
    fn stat_card_renders_plain_warn_and_meter_variants() {
        let plain = ssr::render(|| view! { StatCard(label="Tokens", value="42") });
        assert!(
            plain.contains(r#"class="stat-card""#),
            "case=plain: {plain}"
        );
        assert!(
            plain.contains(r#"<span class="stat-value">42</span>"#),
            "case=value: {plain}"
        );
        assert!(!plain.contains("quota-meter"), "case=no meter: {plain}");
        assert!(!plain.contains("stat-sub"), "case=no sub: {plain}");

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
        assert!(
            meter.contains(r#"class="stat-card warn-accent""#),
            "case=warn: {meter}"
        );
        assert!(
            meter.contains(r#"class="quota-meter""#),
            "case=meter: {meter}"
        );
        assert!(
            meter.contains(r#"style="width:80%""#),
            "case=meter width: {meter}"
        );
        assert!(
            meter.contains(r#"<div class="stat-sub">tokens</div>"#),
            "case=sub: {meter}"
        );
    }

    #[test]
    fn status_pills_map_tones_to_catalog_classes() {
        let cases = [
            (PillTone::Ok, "pill pill-ok"),
            (PillTone::Warn, "pill pill-warn"),
            (PillTone::Err, "pill pill-err"),
            (PillTone::Dim, "pill pill-dim"),
            (PillTone::Info, "pill pill-info"),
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
        assert!(plain.contains("empty-state"), "case=class: {plain}");
        assert!(plain.contains("nothing here"), "case=message: {plain}");
        assert!(!plain.contains("button"), "case=no action: {plain}");

        let action = view! { button(class="btn btn-primary") { "Create" } };
        let with_action =
            ssr::render(move || view! { EmptyState(message="nothing here", action=action) });
        assert!(
            with_action.contains(r#"<button class="btn btn-primary">Create</button>"#),
            "case=action: {with_action}"
        );
    }

    #[test]
    fn period_pills_mark_active_and_use_base_url() {
        let html = ssr::render(|| view! { PeriodPills(active=Period::Days7, base="/admin/usage") });
        assert!(
            html.contains(
                r#"class="pill-option active" type="button" hx-get="/admin/usage?period=7d""#
            ),
            "case=active pill: {html}"
        );
        assert!(
            html.contains(r#"hx-get="/admin/usage?period=MTD""#),
            "case=base url: {html}"
        );
        assert!(
            html.contains(r#""aria-label"="Period filter""#)
                || html.contains(r#"aria-label="Period filter""#),
            "case=group label: {html}"
        );
    }
}
