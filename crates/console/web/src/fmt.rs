//! Number, cost, and time formatting shared by every page.
//!
//! Design-system rule 7: cost displays in dollars with small-value precision
//! under $1 and two decimals above; quota costs display as whole dollars.
//! Design-system rule 3: tabular numerals for every metric.

/// Formats token counts compactly: `1.24M`, `8.1k`, `342`.
pub fn tokens(value: u64) -> String {
    if value >= 1_000_000 {
        let millions = value as f64 / 1_000_000.0;
        let formatted = format!("{millions:.2}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}M")
    } else if value >= 1_000 {
        let thousands = value as f64 / 1_000.0;
        let formatted = format!("{thousands:.1}");
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        format!("{trimmed}k")
    } else {
        format!("{value}")
    }
}

/// Formats a micro-USD amount as a dollar estimate.
pub fn cost(micro_usd: u64) -> String {
    let dollars = micro_usd as f64 / 1_000_000.0;
    if dollars >= 1.0 {
        format!("${dollars:.2}")
    } else {
        format!("${dollars:.4}")
    }
}

/// Formats a quota cost cap or quota-relative cost in whole dollars.
///
/// `docs/specs/console/05-teams.md` and design rule 7: quota costs are whole
/// dollars (`$50`), while metered estimates keep small-value precision.
pub fn quota_cost(micro_usd: u64) -> String {
    let dollars = (micro_usd as f64 / 1_000_000.0).round();
    format!("${dollars:.0}")
}

/// Formats one quota dimension amount in its own unit: cost dimensions in
/// whole dollars, token dimensions in compact tokens.
pub fn quota_bound(
    dimension: &ocp_kernel_quota::Dimension,
    bound: &ocp_kernel_quota::QuotaBound,
) -> String {
    use ocp_kernel_quota::{Dimension, QuotaBound};
    match bound {
        QuotaBound::Unlimited => "unlimited".to_owned(),
        QuotaBound::Finite(amount) => match dimension {
            Dimension::CostTotal | Dimension::CostModel(_) => quota_cost(*amount),
            Dimension::TokensTotal | Dimension::TokensModel(_) => tokens(*amount),
        },
    }
}

/// Formats milliseconds latency as seconds: `1.84s`.
pub fn latency(ms: u64) -> String {
    format!("{:.2}s", ms as f64 / 1_000.0)
}

/// Formats time-to-first-token milliseconds compactly: `120ms` or `1.84s`.
pub fn ttft(ms: u64) -> String {
    if ms < 1_000 {
        format!("{ms}ms")
    } else {
        latency(ms)
    }
}

/// Formats generation speed as `42.5 tok/s`.
pub fn tps(value: f64) -> String {
    format!("{value:.1} tok/s")
}

/// Formats a unix-ms UTC timestamp as `HH:MM:SS`.
pub fn time_of_day(unix_ms: u64) -> String {
    let secs = unix_ms / 1_000 % 86_400;
    format!("{:02}:{:02}:{:02}", secs / 3_600, secs / 60 % 60, secs % 60)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

/// Returns the UTC civil `(year, month, day)` for unix seconds.
pub(crate) fn civil(unix_secs: u64) -> (u64, u64, u64) {
    // Howard Hinnant's civil-from-days algorithm, same family as the kernel's.
    let days = (unix_secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as u64, month as u64, day as u64)
}

/// Formats a unix-seconds UTC date as `Mar 02`.
pub fn date(unix_secs: u64) -> String {
    let (_year, month, day) = civil(unix_secs);
    format!("{} {:02}", MONTHS[(month - 1) as usize], day)
}

/// Formats a unix-ms UTC timestamp as `Mar 02`.
pub fn date_ms(unix_ms: u64) -> String {
    date(unix_ms / 1_000)
}

/// Parses a `YYYY-MM-DD` date input value into unix ms at UTC midnight.
///
/// Returns `None` for malformed input; the requests filter treats
/// unparseable dates as absent rather than erroring, because filter state
/// is user-editable URL text.
pub(crate) fn parse_date_ms(value: &str) -> Option<u64> {
    let mut parts = value.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Howard Hinnant's days-from-civil, the inverse of [`civil`].
    let shifted = if month <= 2 { year - 1 } else { year };
    let era = shifted.div_euclid(400);
    let yoe = shifted - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days).ok()?.checked_mul(86_400_000)
}

/// Formats a unix-ms UTC timestamp as the `YYYY-MM-DD` value a date input
/// round-trips.
pub(crate) fn date_input_value(unix_ms: u64) -> String {
    let (year, month, day) = civil(unix_ms / 1_000);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Formats compact in/out token pairs: `8.1k/1.2k`.
pub fn in_out(input: Option<u64>, output: Option<u64>) -> String {
    format!(
        "{}/{}",
        tokens(input.unwrap_or(0)),
        tokens(output.unwrap_or(0))
    )
}

/// Returns whether a captured response body represents an upstream error payload.
pub fn response_has_error(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.starts_with('{')
        && let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(trimmed)
    {
        return map.get("error").is_some_and(|v| !v.is_null());
    }
    trimmed
        .lines()
        .any(|line| line.trim() == "event: error" || line.trim().starts_with("event:error"))
}

/// Auto-detects and pretty-prints a captured request or response trace payload.
///
/// Returns `(formatted, kind_label)` where `kind_label` is `"JSON"`, `"SSE"`,
/// `"XML"`, or `"TEXT"`.
pub fn trace_payload(raw: &str) -> (String, &'static str) {
    let trimmed = raw.trim();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed) {
        let formatted = serde_json::to_string_pretty(&value).unwrap_or_else(|_| raw.to_owned());
        return (formatted, "JSON");
    }
    if raw
        .lines()
        .any(|line| line.trim_start().starts_with("data:"))
    {
        return (format_sse(raw), "SSE");
    }
    if trimmed.starts_with('<') && trimmed.ends_with('>') {
        return (format_xml(trimmed), "XML");
    }
    (raw.to_owned(), "TEXT")
}

fn format_sse(raw: &str) -> String {
    let mut out = Vec::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        let trimmed_start = line.trim_start();
        if let Some(rest) = trimmed_start.strip_prefix("data:") {
            let payload = rest.trim();
            if payload == "[DONE]" || payload.is_empty() {
                out.push(line.to_owned());
            } else if let Ok(value) = serde_json::from_str::<serde_json::Value>(payload)
                && let Ok(pretty) = serde_json::to_string_pretty(&value)
            {
                out.push(format!("data: {pretty}"));
            } else {
                out.push(line.to_owned());
            }
        } else {
            out.push(line.to_owned());
        }
    }
    out.join("\n")
}

enum XmlToken {
    Tag(String),
    Text(String),
}

fn tokenize_xml(input: &str) -> Vec<XmlToken> {
    let mut tokens = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        if rest.starts_with('<') {
            let end = xml_tag_end(rest);
            tokens.push(XmlToken::Tag(rest[..end].to_owned()));
            rest = &rest[end..];
        } else {
            let next_tag = rest.find('<').unwrap_or(rest.len());
            let text = rest[..next_tag].trim();
            if !text.is_empty() {
                tokens.push(XmlToken::Text(text.to_owned()));
            }
            rest = &rest[next_tag..];
        }
    }
    tokens
}

/// Returns the end index of the tag starting at `rest[0] == '<'`, honoring
/// comment and CDATA terminators and quoted attribute values.
fn xml_tag_end(rest: &str) -> usize {
    if rest.starts_with("<!--") {
        return rest.find("-->").map(|i| i + 3).unwrap_or(rest.len());
    }
    if rest.starts_with("<![CDATA[") {
        return rest.find("]]>").map(|i| i + 3).unwrap_or(rest.len());
    }
    scan_tag_close(rest)
}

/// Scans a tag for its closing `>`, skipping quoted attribute values.
fn scan_tag_close(rest: &str) -> usize {
    let mut quote: Option<char> = None;
    for (idx, ch) in rest.char_indices().skip(1) {
        match quote {
            Some(q) if ch == q => quote = None,
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '>' => return idx + 1,
            _ => {}
        }
    }
    rest.len()
}

fn is_opening_xml_tag(tag: &str) -> bool {
    !tag.starts_with("</")
        && !tag.starts_with("<?")
        && !tag.starts_with("<!")
        && !tag.ends_with("/>")
}

fn format_xml(trimmed: &str) -> String {
    let tokens = tokenize_xml(trimmed);
    let mut lines = Vec::new();
    let mut indent: usize = 0;
    let mut i = 0;
    while i < tokens.len() {
        if let Some(line) = inline_text_line(&tokens, i, indent) {
            lines.push(line);
            i += 3;
            continue;
        }
        match &tokens[i] {
            XmlToken::Tag(tag) => {
                let (line, next_indent) = render_xml_tag_line(tag, indent);
                lines.push(line);
                indent = next_indent;
            }
            XmlToken::Text(text) => {
                lines.push(format!("{}{text}", "  ".repeat(indent)));
            }
        }
        i += 1;
    }
    lines.join("\n")
}

/// Returns the collapsed `<open>text</close>` line when the token triplet at
/// `i` is an opening tag, text node, and closing tag in sequence.
fn inline_text_line(tokens: &[XmlToken], i: usize, indent: usize) -> Option<String> {
    let (XmlToken::Tag(open), Some(XmlToken::Text(text)), Some(XmlToken::Tag(close))) =
        (tokens.get(i)?, tokens.get(i + 1), tokens.get(i + 2))
    else {
        return None;
    };
    if !is_opening_xml_tag(open) || !close.starts_with("</") {
        return None;
    }
    Some(format!("{}{open}{text}{close}", "  ".repeat(indent)))
}

/// Renders one tag line and returns the indent for the following line:
/// closing tags dedent first, opening tags indent after, and self-contained
/// tags (`<?...?>`, `<!...>`, `<.../>') keep the level.
fn render_xml_tag_line(tag: &str, indent: usize) -> (String, usize) {
    if tag.starts_with("</") {
        let indent = indent.saturating_sub(1);
        return (format!("{}{tag}", "  ".repeat(indent)), indent);
    }
    let line = format!("{}{tag}", "  ".repeat(indent));
    if tag.starts_with("<?") || tag.starts_with("<!") || tag.ends_with("/>") {
        (line, indent)
    } else {
        (line, indent + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_formatting_matches_design_examples() {
        let cases = [
            (1_240_000u64, "1.24M"),
            (2_000_000, "2M"),
            (8_100, "8.1k"),
            (860, "860"),
            (490_000, "490k"),
        ];
        for (input, want) in cases {
            assert_eq!(tokens(input), want, "case={input}");
        }
    }

    #[test]
    fn cost_formatting_matches_design_rule() {
        assert_eq!(cost(12_100), "$0.0121", "case=under one dollar");
        assert_eq!(cost(4_100_000), "$4.10", "case=over one dollar");
        assert_eq!(cost(0), "$0.0000", "case=zero");
    }

    #[test]
    fn quota_cost_formats_whole_dollars_and_dimensions_use_their_units() {
        use ocp_kernel_quota::{Dimension, ModelId, QuotaBound};
        assert_eq!(quota_cost(50_000_000), "$50", "case=fifty dollars");
        assert_eq!(quota_cost(12_600_000), "$13", "case=rounded dollars");
        let model = ModelId::new("kimi-k3").expect("model id");
        assert_eq!(
            quota_bound(&Dimension::TokensTotal, &QuotaBound::Finite(2_000_000)),
            "2M",
            "case=tokens bound"
        );
        assert_eq!(
            quota_bound(&Dimension::CostTotal, &QuotaBound::Finite(50_000_000)),
            "$50",
            "case=cost cap formatted as dollars"
        );
        assert_eq!(
            quota_bound(&Dimension::CostModel(model), &QuotaBound::Finite(5_000_000)),
            "$5",
            "case=model cost cap formatted as dollars"
        );
        assert_eq!(
            quota_bound(&Dimension::TokensTotal, &QuotaBound::Unlimited),
            "unlimited",
            "case=unlimited"
        );
    }

    #[test]
    fn date_input_roundtrip() {
        let ms = parse_date_ms("2024-02-22").expect("valid date");
        assert_eq!(date_input_value(ms), "2024-02-22", "case=roundtrip");
        assert_eq!(ms, 1_708_560_000_000, "case=utc midnight");
        let cases = [
            "",
            "2024-13-01",
            "2024-02-32",
            "not-a-date",
            "2024-02",
            "2024-02-22-extra",
        ];
        for case in cases {
            assert_eq!(parse_date_ms(case), None, "case={case}");
        }
    }

    #[test]
    fn civil_dates() {
        assert_eq!(date(1_708_560_000), "Feb 22", "case=known 2024 date");
        assert_eq!(
            time_of_day(1_708_560_000_000 + 3_600_000 * 14 + 60_000 * 32 + 8_000),
            "14:32:08"
        );
    }

    #[test]
    fn trace_payload_formats_json_sse_xml_and_text() {
        let (json_out, json_kind) = trace_payload(r#"  {"model":"kimi-k3","stream":true}  "#);
        assert_eq!(json_kind, "JSON");
        assert_eq!(
            json_out,
            "{\n  \"model\": \"kimi-k3\",\n  \"stream\": true\n}"
        );

        let sse_raw =
            "event: message_start\nid: 1\ndata: {\"type\":\"ping\",\"ok\":true}\n\ndata: [DONE]\n";
        let (sse_out, sse_kind) = trace_payload(sse_raw);
        assert_eq!(sse_kind, "SSE");
        assert_eq!(
            sse_out,
            "event: message_start\nid: 1\ndata: {\n  \"ok\": true,\n  \"type\": \"ping\"\n}\n\ndata: [DONE]"
        );

        let xml_raw = "<?xml version=\"1.0\"?><root><item id=\"1\"><name>foo</name><empty/></item><!-- note --></root>";
        let (xml_out, xml_kind) = trace_payload(xml_raw);
        assert_eq!(xml_kind, "XML");
        assert_eq!(
            xml_out,
            "<?xml version=\"1.0\"?>\n<root>\n  <item id=\"1\">\n    <name>foo</name>\n    <empty/>\n  </item>\n  <!-- note -->\n</root>"
        );

        let (text_out, text_kind) = trace_payload("plain text response");
        assert_eq!(text_kind, "TEXT");
        assert_eq!(text_out, "plain text response");
    }
}
