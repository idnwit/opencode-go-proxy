//! Central server-side rendering helper for the console sycamore templates.
//!
//! Sycamore 0.9.4's [`sycamore::render_to_string`] always runs its hydration
//! registry during SSR, even without the `hydrate` feature. It therefore
//! appends numeric hydration keys such as `data-hk="0.0"` to elements and
//! wraps dynamic nodes with `<!--t-->`, `<!-->`, and `<!--/-->` comments. This
//! console never hydrates: htmx owns interaction (`DESIGN.md` interaction
//! budget). One linear, regex-free pass removes exactly those artifacts so
//! rendered markup matches the design-system templates.
//!
//! Stripping is tag-aware. Text escaping by sycamore turns `<c>` and `>`
//! into entities, so marker comments cannot occur in user text. User text may
//! contain quotes, so `data-hk="..."` sequences are only stripped inside a
//! start tag's attribute list and never from text nodes. Raw-text element
//! bodies (`<script>` and `<style>`) are copied verbatim, so a `<` inside
//! trusted script text never looks like a tag or marker comment.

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
        if bytes[i] != b'<' {
            i = copy_text_chunk(html, i, &mut out);
            continue;
        }
        if let Some(len) = marker_len(&html[i..], &MARKERS) {
            i += len;
            continue;
        }
        i = copy_tag(html, i, &mut out);
    }
    out
}

/// Returns the marker length when `rest` starts with a hydration comment.
fn marker_len(rest: &str, markers: &[&str]) -> Option<usize> {
    markers
        .iter()
        .find(|marker| rest.starts_with(**marker))
        .map(|marker| marker.len())
}

/// Copies the text chunk starting at `from` up to the next `<`, returning
/// the index just past the copied chunk.
fn copy_text_chunk(html: &str, from: usize, out: &mut String) -> usize {
    let bytes = html.as_bytes();
    let next = bytes[from..]
        .iter()
        .position(|&byte| byte == b'<')
        .map_or(bytes.len(), |offset| from + offset);
    out.push_str(&html[from..next]);
    next
}

/// Copies one start or end tag without its `data-hk` attributes, plus the
/// verbatim body when the tag opens a raw-text element. Returns the index
/// just past everything consumed.
fn copy_tag(html: &str, start: usize, out: &mut String) -> usize {
    let bytes = html.as_bytes();
    let end = find_tag_end(bytes, start);
    let tag = &html[start..end];
    out.push_str(&strip_data_hk_from_tag(tag));
    if let Some(name) = raw_text_tag_name(tag) {
        let body_end = raw_text_end(html, end, name);
        out.push_str(&html[end..body_end]);
        return body_end;
    }
    end
}

/// Returns the canonical raw-text element name when `tag` opens one.
fn raw_text_tag_name(tag: &str) -> Option<&'static str> {
    let bytes = tag.as_bytes();
    if bytes.first() != Some(&b'<') || bytes.get(1) == Some(&b'/') {
        return None;
    }
    let mut end = 1;
    while end < bytes.len() && bytes[end].is_ascii_alphabetic() {
        end += 1;
    }
    if end == 1 {
        return None;
    }
    let name = &tag[1..end];
    let canonical = match name {
        _ if name.eq_ignore_ascii_case("script") => "script",
        _ if name.eq_ignore_ascii_case("style") => "style",
        _ => return None,
    };
    let after = *bytes.get(end)?;
    if after != b'>' && after != b'/' && !after.is_ascii_whitespace() {
        return None;
    }
    // HTML parsers treat non-void raw-text elements as open even with a
    // self-closing slash, so `<script/>` still skips to `</script>`.
    Some(canonical)
}

/// Finds the closing tag of a raw-text element body, or `html.len()` if none.
fn raw_text_end(html: &str, from: usize, tag_name: &str) -> usize {
    let bytes = html.as_bytes();
    let needle = tag_name.as_bytes();
    let mut i = from;
    while i + 2 + needle.len() <= bytes.len() {
        if bytes[i] == b'<' && bytes[i + 1] == b'/' {
            let name_end = i + 2 + needle.len();
            if bytes[i + 2..name_end].eq_ignore_ascii_case(needle)
                && bytes.get(name_end).is_some_and(|byte| {
                    matches!(*byte, b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
                })
            {
                return i;
            }
        }
        i += 1;
    }
    bytes.len()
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
    let spans = data_hk_spans(tag.as_bytes());
    if spans.is_empty() {
        return std::borrow::Cow::Borrowed(tag);
    }
    let mut out = String::new();
    let mut last = 0;
    for (start, end) in spans {
        out.push_str(&tag[last..start]);
        last = end;
    }
    out.push_str(&tag[last..]);
    std::borrow::Cow::Owned(out)
}

/// Locates the byte spans of every valid ` data-hk="..."` attribute outside
/// quoted values. Quoted text is skipped so a `data-hk` shape inside an
/// attribute value is never rewritten.
fn data_hk_spans(bytes: &[u8]) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        if consume_quote_step(bytes[i], &mut quote) {
            i += 1;
        } else if let Some(end) = data_hk_attr_end(bytes, i) {
            spans.push((i, end));
            i = end;
        } else {
            i += 1;
        }
    }
    spans
}

/// Advances the quote state machine for one byte, returning whether the
/// byte was quote bookkeeping (an opener, or inside/closing a quoted run).
fn consume_quote_step(byte: u8, quote: &mut Option<u8>) -> bool {
    match quote {
        Some(open) => {
            if byte == *open {
                *quote = None;
            }
            true
        }
        None if byte == b'"' || byte == b'\'' => {
            *quote = Some(byte);
            true
        }
        None => false,
    }
}

/// Returns the end index (just past the closing quote) when a valid
/// ` data-hk="<digits/dots>"` attribute starts at `start`.
fn data_hk_attr_end(bytes: &[u8], start: usize) -> Option<usize> {
    const PREFIX: &[u8] = b" data-hk=\"";
    if !bytes[start..].starts_with(PREFIX) {
        return None;
    }
    let value_start = start + PREFIX.len();
    let mut end = value_start;
    while end < bytes.len() && bytes[end] != b'"' {
        if !(bytes[end].is_ascii_digit() || bytes[end] == b'.') {
            return None;
        }
        end += 1;
    }
    if end < bytes.len() && bytes[end] == b'"' && end > value_start {
        Some(end + 1)
    } else {
        None
    }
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
    fn raw_text_bodies_bypass_marker_and_tag_stripping() {
        let raw = r#"<div data-hk="0.0"><script>if (a < b) { s = "<!--t-->"; }</script><p data-hk="0.1">x</p></div>"#;
        assert_eq!(
            strip_hydration_artifacts(raw),
            r#"<div><script>if (a < b) { s = "<!--t-->"; }</script><p>x</p></div>"#,
            "case=script body verbatim"
        );
        let styled =
            r#"<STYLE data-hk="0.2">.a > .b { content: "<!--/>"; }</STYLE><p data-hk="0.3">y</p>"#;
        assert_eq!(
            strip_hydration_artifacts(styled),
            r#"<STYLE>.a > .b { content: "<!--/>"; }</STYLE><p>y</p>"#,
            "case=style body verbatim"
        );
    }

    #[test]
    fn raw_text_matcher_requires_exact_element_name() {
        let like_style = r#"<style-guide data-hk="0.0"><p data-hk="0.1">x</p></style-guide>"#;
        assert_eq!(
            strip_hydration_artifacts(like_style),
            r#"<style-guide><p>x</p></style-guide>"#,
            "case=prefix name is not raw text"
        );
        let slash_attr = r#"<script src=x/>if (a < b) {}</script><p data-hk="0.2">y</p>"#;
        assert_eq!(
            strip_hydration_artifacts(slash_attr),
            r#"<script src=x/>if (a < b) {}</script><p>y</p>"#,
            "case=non-void raw text ignores slash"
        );
        let slash_tag = r#"<script/>if (a < b) {}</script/><p data-hk="0.2">y</p>"#;
        assert_eq!(
            strip_hydration_artifacts(slash_tag),
            r#"<script/>if (a < b) {}</script/><p>y</p>"#,
            "case=self-closing slash still raw text"
        );
    }

    #[test]
    fn raw_text_without_closing_tag_is_preserved_to_end() {
        let raw = r#"<script data-hk="0.0">if (a < b) {}"#;
        assert_eq!(
            strip_hydration_artifacts(raw),
            r#"<script>if (a < b) {}"#,
            "case=unclosed raw body"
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
