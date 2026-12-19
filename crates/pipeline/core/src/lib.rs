#![doc = include_str!("../README.md")]

use std::fmt;

/// One downstream protocol family carried by the pass-through edge.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum ProtocolFamily {
    /// Anthropic Messages traffic.
    AnthropicMessages,
    /// OpenAI Responses traffic.
    OpenAiResponses,
    /// OpenAI Chat Completions traffic.
    OpenAiChatCompletions,
}

/// Direction of a frame through the forwarding pipeline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    /// Client bytes travelling toward the upstream provider.
    DownstreamToUpstream,
    /// Upstream bytes travelling toward the client.
    UpstreamToDownstream,
}

/// An immutable transport header block.
pub struct HeaderBlock {
    bytes: Vec<u8>,
}

impl HeaderBlock {
    /// Creates a header block from its transport representation.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Returns the exact transport representation.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// One non-empty body chunk.
pub struct BodyChunk {
    bytes: Vec<u8>,
}

impl BodyChunk {
    /// Creates a body chunk from bytes.
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self { bytes }
    }

    /// Returns the exact chunk bytes.
    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// One complete server-sent event.
///
/// Carries the exact wire bytes of the event block (including the terminating
/// blank line) so transforms can forward events byte-identical without ever
/// reserializing them.
pub struct SseEvent {
    event: Option<String>,
    data: Vec<u8>,
    raw: Vec<u8>,
}

impl SseEvent {
    /// Creates one complete event with optional event type and exact data payload.
    ///
    /// The wire representation is synthesized canonically (`event:` line, one
    /// `data:` line per `\n`-separated payload line, LF endings, blank-line
    /// terminator). Frame decoders use [`SseEvent::from_raw`] instead, which
    /// preserves the exact observed bytes.
    pub fn new(event: Option<String>, data: Vec<u8>) -> Self {
        let mut raw = Vec::new();
        if let Some(event) = &event {
            raw.extend_from_slice(b"event: ");
            raw.extend_from_slice(event.as_bytes());
            raw.push(b'\n');
        }
        if data.is_empty() {
            raw.extend_from_slice(b"data:\n");
        } else {
            for line in data.split(|b| *b == b'\n') {
                raw.extend_from_slice(b"data: ");
                raw.extend_from_slice(line);
                raw.push(b'\n');
            }
        }
        raw.push(b'\n');
        Self { event, data, raw }
    }

    /// Creates one event from its exact observed wire bytes.
    ///
    /// `raw` must be the complete event block including its terminating blank
    /// line. `event` and `data` are the parsed fields; they are metadata only
    /// and never affect forwarding.
    pub fn from_raw(event: Option<String>, data: Vec<u8>, raw: Vec<u8>) -> Self {
        Self { event, data, raw }
    }

    /// Returns the SSE event type when present.
    pub fn event(&self) -> Option<&str> {
        self.event.as_deref()
    }

    /// Returns the exact event data payload.
    ///
    /// Multi-line `data:` fields are joined with `\n` per the SSE spec.
    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Returns the exact wire bytes of the event block, including the
    /// terminating blank line.
    pub fn raw_bytes(&self) -> &[u8] {
        &self.raw
    }
}

/// One transport unit handled by a transform.
pub enum Frame {
    /// A complete header block.
    Headers(HeaderBlock),
    /// One body chunk.
    BodyChunk(BodyChunk),
    /// One complete server-sent event.
    ServerSentEvent(SseEvent),
}

impl Frame {
    /// Returns the exact wire bytes carried by this frame.
    ///
    /// Concatenating these bytes over the frames emitted for one stream
    /// reconstructs the stream byte-identical, which is the passthrough
    /// invariant of `docs/architecture/02-transform-pipeline.md`.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Headers(headers) => headers.as_bytes(),
            Self::BodyChunk(chunk) => chunk.as_bytes(),
            Self::ServerSentEvent(event) => event.raw_bytes(),
        }
    }
}

/// A secret header value carried only for the duration of one rewrite.
pub struct SecretHeader {
    value: String,
}

impl SecretHeader {
    /// Creates a redacting secret header wrapper.
    pub fn new(value: String) -> Self {
        Self { value }
    }

    /// Returns the secret for injection into upstream transport.
    pub fn expose(&self) -> &str {
        &self.value
    }
}

impl fmt::Debug for SecretHeader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretHeader(<redacted>)")
    }
}

/// Per-request facts available to a synchronous transform.
pub struct TransformContext {
    direction: Direction,
    protocol: ProtocolFamily,
    session_id: Option<String>,
    authorization: Option<SecretHeader>,
}

impl TransformContext {
    /// Creates transform input facts for one proxied exchange.
    pub fn new(
        direction: Direction,
        protocol: ProtocolFamily,
        session_id: Option<String>,
        authorization: Option<SecretHeader>,
    ) -> Self {
        Self {
            direction,
            protocol,
            session_id,
            authorization,
        }
    }

    /// Returns the frame direction.
    pub fn direction(&self) -> Direction {
        self.direction
    }

    /// Returns the downstream protocol family.
    pub fn protocol(&self) -> ProtocolFamily {
        self.protocol
    }

    /// Returns the upstream session id when one is available.
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// Returns the upstream authorization secret when injection is required.
    pub fn authorization(&self) -> Option<&SecretHeader> {
        self.authorization.as_ref()
    }
}

/// The exact decimal cost representation observed on the wire.
#[derive(Clone, Debug)]
pub struct ObservedCost {
    decimal: String,
}

impl ObservedCost {
    /// Creates an observed cost from the decimal lexeme without interpreting it as floating point.
    pub fn from_decimal_lexeme(decimal: String) -> Self {
        Self { decimal }
    }

    /// Returns the exact decimal lexeme.
    pub fn as_decimal_lexeme(&self) -> &str {
        &self.decimal
    }
}

/// Token usage fields observed on the wire.
pub struct ObservedTokens {
    input: Option<u64>,
    output: Option<u64>,
    reasoning: Option<u64>,
    cache_read: Option<u64>,
    cache_write: Option<u64>,
}

impl ObservedTokens {
    /// Creates observed token fields; absent fields stay absent.
    pub fn new(
        input: Option<u64>,
        output: Option<u64>,
        reasoning: Option<u64>,
        cache_read: Option<u64>,
        cache_write: Option<u64>,
    ) -> Self {
        Self {
            input,
            output,
            reasoning,
            cache_read,
            cache_write,
        }
    }

    /// Returns observed input tokens.
    pub fn input(&self) -> Option<u64> {
        self.input
    }

    /// Returns observed output tokens.
    pub fn output(&self) -> Option<u64> {
        self.output
    }

    /// Returns observed reasoning tokens.
    pub fn reasoning(&self) -> Option<u64> {
        self.reasoning
    }

    /// Returns observed cache-read tokens.
    pub fn cache_read(&self) -> Option<u64> {
        self.cache_read
    }

    /// Returns observed cache-write tokens.
    pub fn cache_write(&self) -> Option<u64> {
        self.cache_write
    }
}

/// Usage fields observed in a response before attribution or persistence.
pub struct UsageObservation {
    protocol: ProtocolFamily,
    model: Option<String>,
    tokens: ObservedTokens,
    cost: Option<ObservedCost>,
    billing_source: Option<String>,
    allowance: Option<ObservedCost>,
}

impl UsageObservation {
    /// Creates a transient wire-level usage observation.
    pub fn new(
        protocol: ProtocolFamily,
        model: Option<String>,
        tokens: ObservedTokens,
        cost: Option<ObservedCost>,
        billing_source: Option<String>,
        allowance: Option<ObservedCost>,
    ) -> Self {
        Self {
            protocol,
            model,
            tokens,
            cost,
            billing_source,
            allowance,
        }
    }

    /// Returns the protocol whose payload produced the observation.
    pub fn protocol(&self) -> ProtocolFamily {
        self.protocol
    }

    /// Returns the exact model id when present.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    /// Returns observed token fields.
    pub fn tokens(&self) -> &ObservedTokens {
        &self.tokens
    }

    /// Returns observed input tokens.
    pub fn input_tokens(&self) -> Option<u64> {
        self.tokens.input()
    }

    /// Returns observed output tokens.
    pub fn output_tokens(&self) -> Option<u64> {
        self.tokens.output()
    }

    /// Returns observed reasoning tokens.
    pub fn reasoning_tokens(&self) -> Option<u64> {
        self.tokens.reasoning()
    }

    /// Returns observed cache-read tokens.
    pub fn cache_read_tokens(&self) -> Option<u64> {
        self.tokens.cache_read()
    }

    /// Returns observed cache-write tokens.
    pub fn cache_write_tokens(&self) -> Option<u64> {
        self.tokens.cache_write()
    }

    /// Returns the exact upstream cost representation when present.
    pub fn cost(&self) -> Option<&ObservedCost> {
        self.cost.as_ref()
    }

    /// Returns the upstream billing source when present.
    pub fn billing_source(&self) -> Option<&str> {
        self.billing_source.as_deref()
    }

    /// Returns upstream allowance consumption when present.
    pub fn allowance(&self) -> Option<&ObservedCost> {
        self.allowance.as_ref()
    }
}

/// One output of a synchronous frame transform.
pub enum Action {
    /// Forward this frame downstream or upstream.
    Forward(Frame),
    /// Replace the input frame with this frame.
    Replace(Frame),
    /// Emit a usage observation without changing forwarded bytes.
    Emit(UsageObservation),
    /// Drop this frame when the protocol contract explicitly allows it.
    Drop,
}

/// A synchronous pure frame transform.
///
/// Implementations must not perform I/O, await, mutate global state, or make
/// forwarding depend on parse success.
pub trait Transform {
    /// Transforms one frame into zero or more ordered actions.
    fn transform(&mut self, frame: Frame, context: &TransformContext) -> Vec<Action>;
}
