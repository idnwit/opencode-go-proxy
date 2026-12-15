# Pipeline frames

Sans-I/O frame reader state machines for transport bytes.

## Quick start

Feed bytes to [`FrameDecoder`]; use emitted frames with pipeline transforms. Events complete at blank-line boundaries (LF or CRLF); concatenating `Frame::as_bytes` over emitted frames reconstructs the input byte-identical. A trailing partial event at end-of-input is dropped rather than emitted corrupt.
