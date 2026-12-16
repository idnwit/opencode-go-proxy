//! Frame decoder tests.
//!
//! The central oracle is reconstruction: concatenating `Frame::as_bytes` over
//! emitted frames must reproduce the input byte-identical for every complete
//! stream, independent of how input was chunked.

use ocp_pipeline_core::Frame;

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
