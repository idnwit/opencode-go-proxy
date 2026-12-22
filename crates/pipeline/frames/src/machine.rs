//! Sans-I/O frame splitting state machines.
//!
//! Two machines live here: a bounded body chunker and a server-sent-events
//! splitter. Both are tolerant of partial input across `feed` boundaries and
//! preserve exact bytes for passthrough reconstruction.

use ocp_pipeline_core::SseEvent;

/// Maximum bytes one body chunk frame carries.
///
/// Named bound per `.rules/engineering.md`; the chunker never accumulates,
/// this only splits oversized single writes. See
/// `docs/architecture/02-transform-pipeline.md` model rule 1.
pub(crate) const MAX_BODY_CHUNK_BYTES: usize = 16 * 1024;

/// Maximum bytes buffered while waiting for one SSE event to complete.
///
/// A partial event crossing this bound is force-emitted as one frame so a
/// malformed upstream cannot grow memory without limit. Named bound per
/// `.rules/engineering.md`.
pub(crate) const MAX_SSE_EVENT_BYTES: usize = 4 * 1024 * 1024;

/// Splits body bytes into bounded chunk frames, emitting immediately.
///
/// Returns the chunk boundaries as byte ranges of the concatenated input;
/// callers copy the bytes out. Nothing is buffered between calls: latency of
/// body forwarding is a transport concern, not a framing one.
pub(crate) fn chunk_bounds(len: usize) -> Vec<(usize, usize)> {
    let mut bounds = Vec::new();
    let mut start = 0;
    while start < len {
        let end = (start + MAX_BODY_CHUNK_BYTES).min(len);
        bounds.push((start, end));
        start = end;
    }
    bounds
}

/// Incremental server-sent-events splitter.
///
/// Events are terminated by a blank line. Line endings may be LF or CRLF,
/// mixed within one stream. Every blank-line-terminated block becomes exactly
/// one frame, including comment-only keepalives, so concatenating
/// [`SseEvent::raw_bytes`] over emitted frames reconstructs the input
/// byte-identical.
pub(crate) struct SseSplitter {
    buffer: Vec<u8>,
    /// Buffer prefix already known to hold no event end; scanning resumes here
    /// so one event costs linear work however many feeds deliver it.
    pub(crate) scan_from: usize,
}

impl SseSplitter {
    pub(crate) fn new() -> Self {
        Self {
            buffer: Vec::new(),
            scan_from: 0,
        }
    }

    pub(crate) fn buffered_len(&self) -> usize {
        self.buffer.len()
    }

    /// Appends bytes and returns every completed event.
    ///
    /// A partial event that crosses [`MAX_SSE_EVENT_BYTES`] is force-emitted
    /// as a best-effort frame rather than buffered without bound.
    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<SseEvent> {
        self.buffer.extend_from_slice(bytes);
        let mut events = Vec::new();
        loop {
            match find_event_end(&self.buffer, self.scan_from) {
                EventScan::End(end) => {
                    let raw: Vec<u8> = self.buffer.drain(..end).collect();
                    self.scan_from = 0;
                    events.push(parse_event(raw));
                }
                EventScan::Resume(from) => {
                    self.scan_from = from;
                    break;
                }
            }
        }
        if self.buffer.len() > MAX_SSE_EVENT_BYTES {
            let raw: Vec<u8> = self.buffer.drain(..).collect();
            self.scan_from = 0;
            events.push(parse_event(raw));
        }
        events
    }

    /// Ends the stream. Trailing bytes never terminated by a blank line are
    /// emitted as one best-effort partial frame rather than dropped: the
    /// passthrough invariant holds for every byte the upstream sent, and the
    /// tolerant parser never fails, so metering extraction of a partial event
    /// still yields nothing when it carries no parseable terminal usage.
    pub(crate) fn finish(&mut self) -> Vec<SseEvent> {
        if self.buffer.is_empty() {
            return Vec::new();
        }
        let raw: Vec<u8> = self.buffer.drain(..).collect();
        self.scan_from = 0;
        vec![parse_event(raw)]
    }
}

/// Outcome of scanning for one event terminator.
enum EventScan {
    /// Exclusive end of the first complete event, past its blank line.
    End(usize),
    /// No terminator yet; the next scan may start at this offset.
    Resume(usize),
}

/// Finds the first complete event in `buffer`, scanning from `from`.
///
/// A line end whose successor bytes have not arrived is undecided, so the
/// resume offset points back at that newline: a terminator split across feeds
/// is still seen whole.
fn find_event_end(buffer: &[u8], from: usize) -> EventScan {
    let mut i = from;
    while i < buffer.len() {
        if buffer[i] != b'\n' {
            i += 1;
            continue;
        }
        // `i` is at the end of a line. A blank line starts right after it.
        let next = i + 1;
        if next >= buffer.len() {
            return EventScan::Resume(i);
        }
        if buffer[next] == b'\n' {
            return EventScan::End(next + 1);
        }
        if buffer[next] == b'\r' {
            if next + 1 >= buffer.len() {
                return EventScan::Resume(i);
            }
            if buffer[next + 1] == b'\n' {
                return EventScan::End(next + 2);
            }
        }
        i = next;
    }
    EventScan::Resume(i)
}

/// Parses one raw event block into an [`SseEvent`], tolerantly.
///
/// Only `data:` and `event:` fields are interpreted; comments and unknown
/// fields still round-trip through the raw bytes. Multi-line `data:` fields
/// are joined with `\n` per the SSE spec.
fn parse_event(raw: Vec<u8>) -> SseEvent {
    let mut event: Option<String> = None;
    let mut data_lines: Vec<&[u8]> = Vec::new();
    for line in raw.split(|b| *b == b'\n') {
        let line = match line.last() {
            Some(b'\r') => &line[..line.len() - 1],
            _ => line,
        };
        if line.is_empty() || line.starts_with(b":") {
            continue;
        }
        // Per the SSE spec a line without a colon is a field whose name is
        // the whole line and whose value is empty.
        let (name, value) = match line.iter().position(|b| *b == b':') {
            Some(colon) => (&line[..colon], strip_one_space(&line[colon + 1..])),
            None => (line, &line[..0]),
        };
        if name == b"data" {
            data_lines.push(value);
        } else if name == b"event" {
            event = Some(String::from_utf8_lossy(value).into_owned());
        }
    }
    let mut data = Vec::new();
    for (index, line) in data_lines.iter().enumerate() {
        if index > 0 {
            data.push(b'\n');
        }
        data.extend_from_slice(line);
    }
    SseEvent::from_raw(event, data, raw)
}

fn strip_one_space(value: &[u8]) -> &[u8] {
    match value.first() {
        Some(b' ') => &value[1..],
        _ => value,
    }
}
