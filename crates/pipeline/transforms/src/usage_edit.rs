//! Targeted `stream_options.include_usage` injection for Chat Completions.
//!
//! Per `docs/specs/core/04-metering.md` the proxy injects
//! `stream_options.include_usage` when the client omits it, so upstream sends
//! a final usage chunk. This is a targeted JSON field edit, not a full parse:
//! the original bytes are spliced at a scanner-located position and every
//! other byte is preserved. The spliced result is validated by a full parse
//! before use; a failed validation discards the edit.

/// Injects `"stream_options":{"include_usage":true}` into a complete JSON
/// request body when absent.
///
/// Returns `None` — meaning forward the original bytes unchanged — when:
///
/// - the body is not a complete top-level JSON object (partial chunks),
/// - `stream_options.include_usage` is already present,
/// - `stream_options` exists but is not an object,
/// - the splice fails post-edit validation for any reason.
pub(crate) fn inject_include_usage(body: &[u8]) -> Option<Vec<u8>> {
    let parsed: serde_json::Value = serde_json::from_slice(body).ok()?;
    let object = parsed.as_object()?;
    // Live-traced fact on both real providers (docs/specs/providers):
    // stream_options on a non-streaming request is a 400, and a missing
    // stream flag means non-streaming — the injection exists solely to make
    // streams meterable, so anything but explicit stream=true forwards
    // untouched.
    if object.get("stream") != Some(&serde_json::Value::Bool(true)) {
        return None;
    }
    match object.get("stream_options") {
        Some(stream_options) => {
            let inner = stream_options.as_object()?;
            if inner.contains_key("include_usage") {
                return None;
            }
            let open = find_key_object_open(body, b"stream_options")?;
            splice_after_open_brace(body, open, b"\"include_usage\":true,")
        }
        None => {
            let open = find_top_object_open(body)?;
            splice_after_open_brace(body, open, b"\"stream_options\":{\"include_usage\":true},")
        }
    }
}

/// Splices `insert` immediately after the opening brace at `open` and
/// validates the result as JSON. Inserting a `"key":value,` fragment directly
/// after `{` is valid for non-empty objects; for an empty object the trailing
/// comma is dropped so no dangling comma precedes `}`.
fn splice_after_open_brace(body: &[u8], open: usize, insert: &[u8]) -> Option<Vec<u8>> {
    let after = skip_ws(body, open + 1);
    let insert = match body.get(after) {
        Some(b'}') if insert.last() == Some(&b',') => &insert[..insert.len() - 1],
        _ => insert,
    };
    let mut out = Vec::with_capacity(body.len() + insert.len());
    out.extend_from_slice(&body[..=open]);
    out.extend_from_slice(insert);
    out.extend_from_slice(&body[open + 1..]);
    // Self-checking oracle: never risk corrupting the request. A failed
    // parse discards the edit; the original forwards unchanged.
    serde_json::from_slice::<serde_json::Value>(&out).ok()?;
    Some(out)
}

/// Position of the first `{` opening the top-level object.
fn find_top_object_open(body: &[u8]) -> Option<usize> {
    let pos = skip_ws(body, 0);
    match body.get(pos) {
        Some(b'{') => Some(pos),
        _ => None,
    }
}

/// Position of the `{` opening the object value of a top-level `key`.
///
/// Scans depth-1 object keys with a JSON-aware scanner so string literals
/// inside values (prompt text mentioning `"stream_options"`) never confuse
/// the search. The input is already validated JSON, so scanning assumes
/// well-formedness and bails out on any surprise.
fn find_key_object_open(body: &[u8], key: &[u8]) -> Option<usize> {
    let mut pos = find_top_object_open(body)? + 1;
    loop {
        pos = skip_ws(body, pos);
        match body.get(pos) {
            Some(b'}') | None => return None,
            Some(b'"') => {}
            Some(_) => return None,
        }
        let key_start = pos + 1;
        let key_end = scan_string_end(body, pos)?;
        let key_bytes = &body[key_start..key_end - 1];
        pos = skip_ws(body, key_end);
        if body.get(pos) != Some(&b':') {
            return None;
        }
        pos = skip_ws(body, pos + 1);
        if key_bytes == key {
            return match body.get(pos) {
                Some(b'{') => Some(pos),
                _ => None,
            };
        }
        pos = skip_value(body, pos)?;
        pos = skip_ws(body, pos);
        match body.get(pos) {
            Some(b',') => pos += 1,
            Some(b'}') => return None,
            _ => return None,
        }
    }
}

fn skip_ws(body: &[u8], mut pos: usize) -> usize {
    while matches!(body.get(pos), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        pos += 1;
    }
    pos
}

/// Given `pos` at an opening quote, returns the index just past the closing
/// quote, honoring backslash escapes.
fn scan_string_end(body: &[u8], pos: usize) -> Option<usize> {
    debug_assert_eq!(body.get(pos), Some(&b'"'));
    let mut i = pos + 1;
    while i < body.len() {
        match body[i] {
            b'\\' => i += 2,
            b'"' => return Some(i + 1),
            _ => i += 1,
        }
    }
    None
}

/// Skips one complete JSON value starting at `pos` in already-validated JSON.
fn skip_value(body: &[u8], pos: usize) -> Option<usize> {
    match *body.get(pos)? {
        b'"' => scan_string_end(body, pos),
        b'{' | b'[' => skip_balanced(body, pos),
        _ => {
            let mut i = pos;
            while i < body.len()
                && !matches!(body[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\n' | b'\r')
            {
                i += 1;
            }
            if i == pos {
                return None;
            }
            Some(i)
        }
    }
}

/// Skips a balanced `{}`/`[]` structure, honoring string literals.
fn skip_balanced(body: &[u8], pos: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = pos;
    while i < body.len() {
        match body[i] {
            b'"' => {
                i = scan_string_end(body, i)?;
                continue;
            }
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}
