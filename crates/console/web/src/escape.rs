//! HTML escaping for the hand-rolled renderer.
//!
//! Renderer choice (`docs/specs/console` design system): templates are plain
//! Rust string composition with every dynamic value passed through [`esc`].
//! `maud` was rejected to keep proc-macro dependencies out of the tree for a
//! markup surface this simple; escaping is centralized here and every page
//! module is forbidden from interpolating unescaped data by review.

/// Escapes the five HTML-significant characters in dynamic text.
pub fn esc(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::esc;

    #[test]
    fn escapes_all_significant_characters() {
        assert_eq!(
            esc("<script>alert(\"x\"&'y')</script>"),
            "&lt;script&gt;alert(&quot;x&quot;&amp;&#39;y&#39;)&lt;/script&gt;"
        );
        assert_eq!(esc("plain"), "plain");
    }
}
