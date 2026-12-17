//! Central server-side rendering helper for the console sycamore templates.
//!
//! Sycamore 0.9.4's [`sycamore::render_to_string`] always runs its hydration
//! registry during SSR, even without the `hydrate` feature. It therefore
//! appends `data-hk="suspense.element"` attributes to elements and wraps
//! dynamic nodes with `<!--t-->`, `<!-->`, and `<!--/-->` comments. This
//! console never hydrates: htmx owns interaction (`DESIGN.md` interaction
//! budget). One linear, regex-free pass removes exactly those artifacts so
//! rendered markup matches the design-system templates.
//!
//! Stripping is tag-aware. Text escaping by sycamore turns `<c>` and `>`
//! into entities, so marker comments cannot occur in user text. User text may
//! contain quotes, so `data-hk="..."` sequences are only stripped inside a
//! start tag's attribute list and never from text nodes.

use sycamore::prelude::View;

/// Renders a sycamore view to clean SSR HTML without hydration artifacts.
pub(crate) fn render(view: impl FnOnce() -> View) -> String {
    let html = sycamore::render_to_string(view);
    strip_hydration_artifacts(&html)
}

/// Renders a full HTML document, prefixing the doctype outside the template.
///
/// Sycamore's `view!` grammar has no doctype node, so the parser-facing
/// `<!doctype html>` line is prepended here instead of escaping it as text.
pub(crate) fn render_document(view: impl FnOnce() -> View) -> String {
    let body = render(view);
    format!("<!doctype html>\n{body}")
}

/// Removes sycamore's hydration-only attributes and comment markers.
///
/// Complexity is linear in `html.len()`; the scan copies text chunks, drops
/// exact comment markers, and rewrites start tags without `data-hk="N.M"`
/// attributes. Attribute values are never touched.
pub(crate) fn strip_hydration_artifacts(html: &str) -> String {
    const MARKERS: [&str; 3] = ["<!--t-->", "<!--/-->", "<!-->"];
    let bytes = html.as_bytes();
    let mut out = String::with_capacity(html.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &html[i..];
            let mut skipped_marker = false;
            for marker in MARKERS {
                if rest.starts_with(marker) {
                    i += marker.len();
                    skipped_marker = true;
                    break;
                }
            }
            if skipped_marker {
                continue;
            }
            let end = find_tag_end(bytes, i);
            out.push_str(&strip_data_hk_from_tag(&html[i..end]));
            i = end;
        } else {
            let next = bytes[i..]
                .iter()
                .position(|&byte| byte == b'<')
                .map_or(bytes.len(), |offset| i + offset);
            out.push_str(&html[i..next]);
            i = next;
        }
    }
    out
}

/// Finds the byte just past a start or end tag, respecting quoted values.
fn find_tag_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let byte = bytes[i];
        match quote {
            Some(open) => {
                if byte == open {
                    quote = None;
                }
            }
            None => match byte {
                b'"' | b'\'' => quote = Some(byte),
                b'>' => return i + 1,
                _ => {}
            },
        }
        i += 1;
    }
    bytes.len()
}

/// Drops ` data-hk="<digits/dots>"` attributes from one tag slice.
fn strip_data_hk_from_tag(tag: &str) -> std::borrow::Cow<'_, str> {
    const PREFIX: &[u8] = b" data-hk=\"";
    let bytes = tag.as_bytes();
    let mut out = String::new();
    let mut last = 0;
    let mut i = 0;
    let mut quote: Option<u8> = None;
    let mut changed = false;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(open) = quote {
            if byte == open {
                quote = None;
            }
            i += 1;
            continue;
        }
        if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(PREFIX) {
            let value_start = i + PREFIX.len();
            let mut end = value_start;
            let mut valid = true;
            while end < bytes.len() && bytes[end] != b'"' {
                if !(bytes[end].is_ascii_digit() || bytes[end] == b'.') {
                    valid = false;
                    break;
                }
                end += 1;
            }
            if valid && end < bytes.len() && bytes[end] == b'"' && end > value_start {
                out.push_str(&tag[last..i]);
                i = end + 1;
                last = i;
                changed = true;
                continue;
            }
        }
        i += 1;
    }
    if !changed {
        return std::borrow::Cow::Borrowed(tag);
    }
    out.push_str(&tag[last..]);
    std::borrow::Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sycamore::prelude::*;

    #[test]
    fn renders_clean_markup_without_hydration_markers() {
        let html = render(|| {
            let label = "value".to_owned();
            view! {
                div(class="box") {
                    p { (label) }
                    span { "static" }
                }
            }
        });
        assert!(!html.contains("data-hk"), "case=no data-hk: {html}");
        assert!(!html.contains("<!--"), "case=no comments: {html}");
        assert_eq!(
            html, r#"<div class="box"><p>value</p><span>static</span></div>"#,
            "case=clean markup"
        );
    }

    #[test]
    fn strips_dynamic_text_markers_from_sycamore_output() {
        let html = render(|| {
            let name = "world";
            view! { p { (format!("hello {name}")) } }
        });
        assert_eq!(
            html, "<p>hello world</p>",
            "case=dynamic text markers stripped"
        );
        assert!(!html.contains("<!--"), "case=no marker comments: {html}");
    }

    #[test]
    fn strips_artifacts_from_raw_sycamore_output() {
        let raw = r#"<div data-hk="0.0"><!--t-->hello<!--><p data-hk="0.1">x</p><!--/--></div>"#;
        assert_eq!(
            strip_hydration_artifacts(raw),
            "<div>hello<p>x</p></div>",
            "case=raw markers and data-hk removed"
        );
    }

    #[test]
    fn escaping_protects_text_and_attributes() {
        let hostile_text = "</script><script>alert('x')</script> & \"q\"".to_owned();
        let hostile_attr = "\"><script>alert(1)</script> & 'x'".to_owned();
        let html = render(move || {
            view! {
                div("hx-get"=hostile_attr) {
                    p { (hostile_text) }
                }
            }
        });
        assert!(!html.contains("<script>"), "case=no raw script tag: {html}");
        assert!(
            !html.contains("</script>"),
            "case=no raw closing script tag: {html}"
        );
        assert!(
            html.contains("&lt;/script&gt;&lt;script&gt;"),
            "case=text angle brackets escaped: {html}"
        );
        assert!(
            html.contains("&amp;"),
            "case=text ampersand escaped: {html}"
        );
        assert!(
            html.contains("&quot;&gt;&lt;script&gt;"),
            "case=attribute quote and tags escaped: {html}"
        );
        assert!(
            html.contains(r#"hx-get="&quot;&gt;&lt;script&gt;alert(1)&lt;/script&gt; &amp; 'x'""#),
            "case=attribute value stays inside quotes: {html}"
        );
    }

    #[test]
    fn user_text_with_marker_shape_is_preserved() {
        let text = r#" data-hk="0.0" <!--/-->"#.to_owned();
        let html = render(move || view! { p { (text) } });
        assert_eq!(
            html, r#"<p> data-hk="0.0" &lt;!--/--&gt;</p>"#,
            "case=user text is not rewritten"
        );
    }

    #[test]
    fn raw_script_content_is_not_escaped() {
        let html = render(|| view! { script(dangerously_set_inner_html=GLOBAL_SCRIPT) });
        assert!(
            html.contains("document.addEventListener"),
            "case=script kept"
        );
        assert!(
            html.contains("navigator.clipboard.writeText"),
            "case=js intact"
        );
        assert!(html.starts_with("<script>"), "case=script tag present");
        assert!(html.ends_with("</script>"), "case=script closed");
    }

    const GLOBAL_SCRIPT: &str =
        "document.addEventListener('click', () => navigator.clipboard.writeText('x'));";
}
