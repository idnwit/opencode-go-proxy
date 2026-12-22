# Pipeline frames

Sans-I/O frame reader state machines for transport bytes.

## Quick start

Feed bytes to [`FrameDecoder`]; use emitted frames with pipeline transforms. Events complete at blank-line boundaries (LF or CRLF); concatenating `Frame::as_bytes` over emitted frames reconstructs the input byte-identical. A trailing partial event at end-of-input is emitted as one final frame, so no byte is lost.

## Tested behaviors

SSE reconstruction:
- Complete streams reconstruct byte-identically under every two-part input split.
- Unrecognized garbage, empty blocks, comments, binary bytes, and mixed LF/CRLF pass through byte-identically.
- Events never emit before blank-line termination.
- Trailing partial events emit as one frame at end-of-input.
- Multiline data joins with LF while event names and payloads parse.
- Comment-only keepalives remain one raw frame.

Body chunks:
- Body input passes through immediately and reconstructs byte-identically.
- Oversized body input splits into 16 KiB frames plus remainder.
- Empty body input emits nothing.
- Small-feed fragmentation never changes SSE frame count or bytes.
- Scanning resumes across feeds and matches a reference splitter for every split of a small corpus.
