//! Progressive-enhancement `uPlot` chart wrapper for Ferrite dark theme.
//!
//! Serializes [`ChartSpec`] into an HTML-escaped `data-fe-chart` attribute so
//! no dynamic data ever passes through `dangerously_set_inner_html`. A static
//! initializer in [`crate::shell::GLOBAL_SCRIPT`] mounts `uPlot` over the
//! server-rendered SVG fallback when `window.uPlot` is available.

use sycamore::prelude::*;

const UPLOT_PALETTE: [&str; 5] = ["#3987e5", "#199e70", "#9085e9", "#d55181", "#ee8a45"];

/// Returns the Ferrite dark series palette (`--series-1..4`, `--accent`).
pub(crate) fn uplot_palette() -> &'static [&'static str] {
    &UPLOT_PALETTE
}

/// Supported `uPlot` rendering modes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ChartKind {
    #[allow(dead_code)]
    Line,
    StackedBars,
    Bars,
}

/// Columnar specification serialized into `data-fe-chart`.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(crate) struct ChartSpec {
    pub(crate) kind: ChartKind,
    pub(crate) sync: Option<String>,
    pub(crate) labels: Vec<String>,
    pub(crate) colors: Vec<String>,
    pub(crate) timestamps: Vec<i64>,
    pub(crate) series: Vec<Vec<Option<f64>>>,
}

/// Props for [`UPlotChart`].
#[derive(Props)]
pub(crate) struct UPlotChartProps {
    spec: ChartSpec,
    fallback: View,
}

/// Progressive-enhancement `uPlot` container wrapping a server-rendered SVG
/// fallback.
#[component]
pub(crate) fn UPlotChart(props: UPlotChartProps) -> View {
    let json_str = serde_json::to_string(&props.spec).unwrap_or_else(|_| "{}".to_owned());
    let sync_attr = props.spec.sync;
    let fallback = props.fallback;
    view! {
        div(
            class="fe-chart fe-uplot",
            "data-fe-chart"=json_str,
            "data-fe-sync"=sync_attr
        ) {
            div(class="fe-uplot__mount") {}
            div(class="fe-uplot__fallback") { (fallback) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssr;

    fn extract_attr<'a>(html: &'a str, name: &str) -> &'a str {
        let needle = format!("{name}=\"");
        let start = html.find(&needle).expect("attribute present") + needle.len();
        let end = html[start..].find('"').expect("attribute closing quote") + start;
        &html[start..end]
    }

    fn html_unescape(raw: &str) -> String {
        let mut out = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(amp) = rest.find('&') {
            out.push_str(&rest[..amp]);
            rest = &rest[amp..];
            if let Some(after) = rest.strip_prefix("&quot;") {
                out.push('"');
                rest = after;
            } else if let Some(after) = rest.strip_prefix("&lt;") {
                out.push('<');
                rest = after;
            } else if let Some(after) = rest.strip_prefix("&gt;") {
                out.push('>');
                rest = after;
            } else if let Some(after) = rest.strip_prefix("&amp;") {
                out.push('&');
                rest = after;
            } else if let Some(after) = rest.strip_prefix("&#39;") {
                out.push('\'');
                rest = after;
            } else if let Some(after) = rest.strip_prefix("&#x27;") {
                out.push('\'');
                rest = after;
            } else {
                out.push('&');
                rest = &rest[1..];
            }
        }
        out.push_str(rest);
        out
    }

    #[test]
    fn chart_kind_serializes_kebab_case_and_palette_matches_ferrite() {
        assert_eq!(
            serde_json::to_string(&ChartKind::Line).expect("line"),
            "\"line\""
        );
        assert_eq!(
            serde_json::to_string(&ChartKind::StackedBars).expect("stacked-bars"),
            "\"stacked-bars\""
        );
        assert_eq!(
            serde_json::to_string(&ChartKind::Bars).expect("bars"),
            "\"bars\""
        );
        assert_eq!(
            uplot_palette(),
            &["#3987e5", "#199e70", "#9085e9", "#d55181", "#ee8a45"]
        );
    }

    #[test]
    fn uplot_chart_renders_shell_fallback_and_valid_json_attribute() {
        let spec = ChartSpec {
            kind: ChartKind::StackedBars,
            sync: Some("usage".to_owned()),
            labels: vec!["kimi-k3".to_owned()],
            colors: vec![uplot_palette()[0].to_owned()],
            timestamps: vec![1_700_000_000, 1_700_086_400],
            series: vec![vec![Some(10.0), Some(20.0)]],
        };
        let html = ssr::render(move || {
            let fallback = view! { svg() { rect(width="10", height="10") {} } };
            view! { UPlotChart(spec=spec, fallback=fallback) }
        });

        assert!(
            !html.contains("data-hk") && !html.contains("<!--"),
            "case=no hydration artifacts: {html}"
        );
        assert!(
            html.contains("class=\"fe-chart fe-uplot\""),
            "case=root classes: {html}"
        );
        assert!(
            html.contains("data-fe-sync=\"usage\""),
            "case=sync attr: {html}"
        );
        assert!(
            html.contains("<div class=\"fe-uplot__mount\"></div>"),
            "case=mount container: {html}"
        );
        assert!(
            html.contains("<div class=\"fe-uplot__fallback\"><svg>"),
            "case=fallback container: {html}"
        );

        let encoded = extract_attr(&html, "data-fe-chart");
        let decoded = html_unescape(encoded);
        let parsed: serde_json::Value = serde_json::from_str(&decoded).expect("valid json");
        assert_eq!(parsed["kind"], "stacked-bars");
        assert_eq!(parsed["sync"], "usage");
        assert_eq!(parsed["labels"], serde_json::json!(["kimi-k3"]));
        assert_eq!(
            parsed["timestamps"],
            serde_json::json!([1_700_000_000, 1_700_086_400])
        );
        assert_eq!(parsed["series"], serde_json::json!([[10.0, 20.0]]));
    }

    #[test]
    fn uplot_chart_escapes_script_tags_and_quotes_in_labels() {
        let hostile = "</script><script>alert(\"x\")</script> & 'y'".to_owned();
        let spec = ChartSpec {
            kind: ChartKind::Bars,
            sync: None,
            labels: vec![hostile.clone()],
            colors: vec![uplot_palette()[4].to_owned()],
            timestamps: vec![1_700_000_000],
            series: vec![vec![Some(5.0)]],
        };
        let html = ssr::render(move || {
            let fallback = view! { svg() {} };
            view! { UPlotChart(spec=spec, fallback=fallback) }
        });

        assert!(!html.contains("<script>"), "case=no raw script: {html}");
        assert!(
            !html.contains("</script>"),
            "case=no raw closing script: {html}"
        );
        assert!(
            !html.contains("data-fe-sync"),
            "case=omit None sync attr: {html}"
        );
        assert!(
            !html.contains("data-hk") && !html.contains("<!--"),
            "case=no hydration artifacts: {html}"
        );

        let encoded = extract_attr(&html, "data-fe-chart");
        let decoded = html_unescape(encoded);
        let parsed: serde_json::Value = serde_json::from_str(&decoded).expect("valid json");
        assert_eq!(parsed["labels"][0], hostile);
    }
}
