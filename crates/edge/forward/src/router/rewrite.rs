// roadmap: RM-A4
//! Lossless top-level JSON `model` rewrite used by strict alias routing.
//!
//! This module is deliberately lexical rather than a full JSON object model:
//! alias resolution may change the model string, but every unrelated byte of
//! a pass-through request must survive unchanged.

use ocp_edge_api::{ErrorCode, ProxyError};

/// Rewrites only the top-level body `model` string.
///
/// The edit is exactly the declared alias-resolution transform of spec
/// resolution rule 3: unrelated bytes keep their original whitespace, key
/// order, escapes, and numeric lexemes. Admission has already established
/// that the body is JSON with a string `model`; if the surgical scanner
/// cannot find that shape the rewrite fails closed instead of risking an
/// alias crossing upstream.
pub(super) fn rewrite_model(body: &[u8], upstream_model: &str) -> Result<Vec<u8>, ProxyError> {
    let spans = model_value_spans(body);
    if spans.is_empty() {
        return Err(ProxyError::new(
            ErrorCode::ValidationError,
            "model must be a configured alias",
        ));
    }
    let replacement = serde_json::to_vec(upstream_model).map_err(|_| {
        ProxyError::new(ErrorCode::ValidationError, "invalid upstream model target")
    })?;
    let mut rewritten = Vec::with_capacity(body.len() + replacement.len());
    let mut cursor = 0;
    for (start, end) in spans {
        rewritten.extend_from_slice(&body[cursor..start]);
        rewritten.extend_from_slice(&replacement);
        cursor = end;
    }
    rewritten.extend_from_slice(&body[cursor..]);
    Ok(rewritten)
}

/// Returns the quote-inclusive spans of every top-level `model` string value.
///
/// `extract_model` uses serde's last-duplicate-object semantics. Rewriting
/// every duplicate is conservative: no representation of the alias can leak
/// through a repeated key, while ordinary single-key bodies keep every byte
/// outside the value span unchanged.
fn model_value_spans(body: &[u8]) -> Vec<(usize, usize)> {
    let mut tokens = JsonTokens::new(body);
    let mut scanner = TopLevelModelScanner::default();
    while let Some(token) = tokens.next_token() {
        scanner.observe(token, &mut tokens);
    }
    scanner.spans
}

/// Finite-state object scanner. Each transition stays in one small helper so
/// the lossless lexer remains simple enough to audit byte-for-byte.
#[derive(Default)]
struct TopLevelModelScanner {
    depth: usize,
    expecting_key: bool,
    spans: Vec<(usize, usize)>,
}

impl TopLevelModelScanner {
    fn observe(&mut self, token: ScanToken, tokens: &mut JsonTokens<'_>) {
        match token {
            ScanToken::Punct(byte) => self.observe_punct(byte),
            ScanToken::String { start, end } => self.observe_string(tokens, start, end),
            ScanToken::Atom => {}
        }
    }

    fn observe_punct(&mut self, byte: u8) {
        match byte {
            b'{' => self.open_object(),
            b'[' => self.depth += 1,
            b'}' | b']' => self.depth = self.depth.saturating_sub(1),
            b',' => self.comma(),
            _ => {}
        }
    }

    fn observe_string(&mut self, tokens: &mut JsonTokens<'_>, start: usize, end: usize) {
        if self.depth != 1 || !self.expecting_key {
            return;
        }
        self.expecting_key = false;
        if !key_is_model(tokens.body, start, end) {
            return;
        }
        if let Some(span) = string_value_after_key(tokens) {
            self.spans.push(span);
        }
    }

    fn open_object(&mut self) {
        self.depth += 1;
        if self.depth == 1 {
            self.expecting_key = true;
        }
    }

    fn comma(&mut self) {
        if self.depth == 1 {
            self.expecting_key = true;
        }
    }
}

fn key_is_model(body: &[u8], start: usize, end: usize) -> bool {
    serde_json::from_slice::<String>(&body[start..end]).is_ok_and(|key| key == "model")
}

/// Consumes the colon and complete value following one already read object
/// key, returning the span only when that value is a string. Non-string
/// values matter because an earlier duplicate `model` key can be an object or
/// array; skipping the whole value keeps the outer object scanner aligned.
fn string_value_after_key(tokens: &mut JsonTokens<'_>) -> Option<(usize, usize)> {
    match tokens.next_token() {
        Some(ScanToken::Punct(b':')) => {}
        _ => return None,
    }
    match tokens.next_token() {
        Some(ScanToken::String { start, end }) => Some((start, end)),
        Some(ScanToken::Punct(b'{' | b'[')) => {
            skip_nested_value(tokens);
            None
        }
        _ => None,
    }
}

/// Consumes the remainder of one nested array or object whose opening token
/// was already read. Strings arrive as single tokens, so structural bytes
/// inside them never affect the depth count.
fn skip_nested_value(tokens: &mut JsonTokens<'_>) {
    let mut depth = 1usize;
    while depth > 0 {
        match tokens.next_token() {
            Some(ScanToken::Punct(b'{' | b'[')) => depth += 1,
            Some(ScanToken::Punct(b'}' | b']')) => depth -= 1,
            Some(_) => {}
            None => break,
        }
    }
}

/// One lexical token sufficient for top-level JSON object scanning.
pub(super) enum ScanToken {
    Punct(u8),
    String { start: usize, end: usize },
    Atom,
}

/// A lossless-enough JSON tokenizer: strings carry exact source spans, atoms
/// only need to be skipped, and escapes keep structural bytes inside strings
/// invisible to the object parser.
pub(super) struct JsonTokens<'a> {
    body: &'a [u8],
    cursor: usize,
}

impl<'a> JsonTokens<'a> {
    pub(super) fn new(body: &'a [u8]) -> Self {
        Self { body, cursor: 0 }
    }

    /// Returns the offset just past the last token.
    pub(super) fn position(&self) -> usize {
        self.cursor
    }

    pub(super) fn next_token(&mut self) -> Option<ScanToken> {
        self.skip_whitespace();
        let byte = *self.body.get(self.cursor)?;
        if byte == b'"' {
            return self.string_token();
        }
        if matches!(byte, b'{' | b'}' | b'[' | b']' | b',' | b':') {
            self.cursor += 1;
            return Some(ScanToken::Punct(byte));
        }
        self.skip_atom();
        Some(ScanToken::Atom)
    }

    fn string_token(&mut self) -> Option<ScanToken> {
        let start = self.cursor;
        self.cursor += 1;
        let mut escaped = false;
        while let Some(byte) = self.body.get(self.cursor) {
            let byte = *byte;
            self.cursor += 1;
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                return Some(ScanToken::String {
                    start,
                    end: self.cursor,
                });
            }
        }
        None
    }

    fn skip_atom(&mut self) {
        while let Some(byte) = self.body.get(self.cursor) {
            if is_json_space(*byte) || matches!(*byte, b'{' | b'}' | b'[' | b']' | b',' | b':') {
                return;
            }
            self.cursor += 1;
        }
    }

    fn skip_whitespace(&mut self) {
        while self
            .body
            .get(self.cursor)
            .is_some_and(|byte| is_json_space(*byte))
        {
            self.cursor += 1;
        }
    }
}

fn is_json_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\n' | b'\r' | b'\t')
}
