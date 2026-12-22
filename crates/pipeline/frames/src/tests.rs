//! Frame decoder tests.
//!
//! The central oracle is reconstruction: concatenating `Frame::as_bytes` over
//! emitted frames must reproduce the input byte-identical for every complete
//! stream, independent of how input was chunked.

use ocp_pipeline_core::Frame;

use crate::machine::SseSplitter;
use crate::{FrameDecoder, FrameDecoderMode};

fn decode_all(mode: FrameDecoderMode, chunks: &[&[u8]]) -> Vec<Frame> {
    let mut decoder = FrameDecoder::new(mode);
    let mut frames = Vec::new();
    for chunk in chunks {
        frames.extend(decoder.accept(chunk));
    }
    frames.extend(decoder.finish());
    frames
}

fn reconstructed(frames: &[Frame]) -> Vec<u8> {
    let mut out = Vec::new();
    for frame in frames {
        out.extend_from_slice(frame.as_bytes());
    }
    out
}

/// Feeds `input` split at every single position and asserts the emitted frames
/// reconstruct the input exactly and the frame count never changes.
fn assert_split_invariant(input: &[u8], want_frames: usize) {
    for split in 0..=input.len() {
        let frames = decode_all(
            FrameDecoderMode::ServerSentEvents,
            &[&input[..split], &input[split..]],
        );
        assert_eq!(
            frames.len(),
            want_frames,
            "split={split} frame count changed"
        );
        assert_eq!(
            reconstructed(&frames),
            input,
            "split={split} reconstruction mismatch"
        );
    }
}

#[test]
fn byte_identical_reconstruction_for_complete_streams() {
    let input: &[u8] = b"event: message_start\ndata: {\"type\":\"message_start\"}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":15}}\n\ndata: [DONE]\n\n";
    assert_split_invariant(input, 3);
}

#[test]
fn byte_identical_passthrough_of_unrecognized_garbage() {
    let garbage: &[u8] =
        b"garbage line with no colon\n\n\x00\x01\xff binary crap\n\n:comment only\n\n\n\ndata:\n\n";
    // Five blank-line-terminated blocks: two garbage, one comment, one empty, one empty-data.
    assert_split_invariant(garbage, 5);
}

#[test]
fn byte_identical_with_crlf_and_mixed_line_endings() {
    let input: &[u8] = b"event: message_delta\r\ndata: {\"a\":1}\r\n\r\ndata: {\"b\":2}\n\r\n\ndata: {\"c\":3}\r\n\n";
    assert_split_invariant(input, 3);
}

#[test]
fn partial_frames_never_emit_before_blank_line() {
    let mut decoder = FrameDecoder::new(FrameDecoderMode::ServerSentEvents);
    assert!(decoder.accept(b"data: {\"part").is_empty());
    assert!(decoder.accept(b"\":\"one\"}\n").is_empty());
    assert_eq!(decoder.buffered_len(), 21);
    let frames = decoder.accept(b"\n");
    assert_eq!(frames.len(), 1);
    assert_eq!(decoder.buffered_len(), 0);
}

#[test]
fn trailing_partial_event_is_preserved_at_finish() {
    let input: &[u8] = b"data: complete\n\ndata: partial-no-terminator";
    let frames = decode_all(FrameDecoderMode::ServerSentEvents, &[input]);
    assert_eq!(frames.len(), 2, "partial trailing bytes form one frame");
    assert_eq!(
        reconstructed(&frames),
        input,
        "trailing bytes survive byte-identical"
    );
    let Frame::ServerSentEvent(event) = &frames[1] else {
        panic!("expected sse frame");
    };
    assert_eq!(event.data(), b"partial-no-terminator");
}

#[test]
fn finish_on_empty_buffer_emits_nothing() {
    let mut decoder = FrameDecoder::new(FrameDecoderMode::ServerSentEvents);
    assert!(decoder.finish().is_empty());
}

#[test]
fn colonless_data_line_is_empty_value_field() {
    let frames = decode_all(FrameDecoderMode::ServerSentEvents, &[b"data\nevent\n\n"]);
    assert_eq!(frames.len(), 1);
    let Frame::ServerSentEvent(event) = &frames[0] else {
        panic!("expected sse frame");
    };
    assert_eq!(
        event.data(),
        b"",
        "colon-less data line carries an empty value"
    );
    assert_eq!(
        event.event(),
        Some(""),
        "colon-less event line carries an empty value"
    );
}

#[test]
fn multiline_data_fields_join_with_lf() {
    let frames = decode_all(
        FrameDecoderMode::ServerSentEvents,
        &[b"data: first\ndata: second\ndata:third\n\n"],
    );
    assert_eq!(frames.len(), 1);
    let Frame::ServerSentEvent(event) = &frames[0] else {
        panic!("expected sse frame");
    };
    assert_eq!(event.data(), b"first\nsecond\nthird");
}

#[test]
fn event_type_and_data_are_parsed() {
    let frames = decode_all(
        FrameDecoderMode::ServerSentEvents,
        &[b"event: response.completed\ndata: {\"type\":\"response.completed\"}\n\n"],
    );
    let Frame::ServerSentEvent(event) = &frames[0] else {
        panic!("expected sse frame");
    };
    assert_eq!(event.event(), Some("response.completed"));
    assert_eq!(event.data(), b"{\"type\":\"response.completed\"}");
}

#[test]
fn comment_only_keepalive_is_one_frame() {
    let frames = decode_all(FrameDecoderMode::ServerSentEvents, &[b": keepalive\n\n"]);
    assert_eq!(frames.len(), 1);
    let Frame::ServerSentEvent(event) = &frames[0] else {
        panic!("expected sse frame");
    };
    assert!(event.event().is_none());
    assert!(event.data().is_empty());
    assert_eq!(event.raw_bytes(), b": keepalive\n\n");
}

#[test]
fn body_chunks_pass_through_immediately() {
    let frames = decode_all(FrameDecoderMode::BodyChunks, &[b"hello ", b"world"]);
    assert_eq!(frames.len(), 2);
    assert_eq!(reconstructed(&frames), b"hello world");
}

#[test]
fn body_chunks_split_oversized_input() {
    let big = vec![b'x'; 16 * 1024 * 2 + 5];
    let frames = decode_all(FrameDecoderMode::BodyChunks, &[&big]);
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[0].as_bytes().len(), 16 * 1024);
    assert_eq!(frames[2].as_bytes().len(), 5);
    assert_eq!(reconstructed(&frames), big);
}

#[test]
fn body_chunks_empty_input_emits_nothing() {
    let frames = decode_all(FrameDecoderMode::BodyChunks, &[b"", b""]);
    assert!(frames.is_empty());
}

#[test]
fn sse_frames_never_split_mid_event_across_many_small_feeds() {
    let input: &[u8] = b"data: {\"usage\":{\"input_tokens\":10}}\n\n";
    for feed_size in [1usize, 2, 3, 7] {
        let mut decoder = FrameDecoder::new(FrameDecoderMode::ServerSentEvents);
        let mut frames = Vec::new();
        for chunk in input.chunks(feed_size) {
            frames.extend(decoder.accept(chunk));
        }
        frames.extend(decoder.finish());
        assert_eq!(frames.len(), 1, "feed_size={feed_size}");
        assert_eq!(reconstructed(&frames), input, "feed_size={feed_size}");
    }
}

#[test]
fn empty_stream_emits_nothing() {
    let frames = decode_all(FrameDecoderMode::ServerSentEvents, &[]);
    assert!(frames.is_empty());
}

/// Quadratic but obviously correct oracle: the length of the first event is
/// the shortest prefix ending in a blank line, checked from byte 0 each time.
fn reference_frames(mut input: &[u8]) -> Vec<Vec<u8>> {
    let mut frames = Vec::new();
    while let Some(end) = (1..=input.len())
        .find(|&end| input[..end].ends_with(b"\n\n") || input[..end].ends_with(b"\n\r\n"))
    {
        frames.push(input[..end].to_vec());
        input = &input[end..];
    }
    if !input.is_empty() {
        frames.push(input.to_vec());
    }
    frames
}

#[test]
fn resumed_scan_matches_reference_for_every_split_of_a_small_corpus() {
    let alphabet = [b'\n', b'\r', b'a'];
    for len in 0..=7_u32 {
        for code in 0..alphabet.len().pow(len) {
            let input: Vec<u8> = (0..len)
                .map(|digit| alphabet[code / alphabet.len().pow(digit) % alphabet.len()])
                .collect();
            let want = reference_frames(&input);
            // Every subset of cut positions, so every multi-feed split.
            for cuts in 0..1_u32 << len.saturating_sub(1) {
                let chunks: Vec<&[u8]> = split_at_cuts(&input, cuts);
                let got: Vec<Vec<u8>> = decode_all(FrameDecoderMode::ServerSentEvents, &chunks)
                    .iter()
                    .map(|frame| frame.as_bytes().to_vec())
                    .collect();
                assert_eq!(got, want, "input={input:?} cuts={cuts:b}");
            }
        }
    }
}

fn split_at_cuts(input: &[u8], cuts: u32) -> Vec<&[u8]> {
    let mut chunks = Vec::new();
    let mut start = 0;
    for end in 1..input.len() {
        if cuts & (1 << (end - 1)) != 0 {
            chunks.push(&input[start..end]);
            start = end;
        }
    }
    chunks.push(&input[start..]);
    chunks
}

#[test]
fn feeds_resume_scanning_instead_of_restarting() {
    let mut splitter = SseSplitter::new();
    // (feed, emitted events, resume offset within the remaining buffer)
    let steps: [(&[u8], usize, usize); 7] = [
        (b"data: abc", 0, 9),
        (b"def", 0, 12),
        // An undecided line end is rescanned from its own newline.
        (b"\n", 0, 12),
        (b"\r", 0, 12),
        (b"x", 0, 15),
        (b"\n\nda", 1, 2),
        (b"ta: y\r\n\r\n", 1, 0),
    ];
    for (step, (feed, events, resume)) in steps.into_iter().enumerate() {
        assert_eq!(splitter.feed(feed).len(), events, "step={step} events");
        assert_eq!(splitter.scan_from, resume, "step={step} resume");
    }
}
