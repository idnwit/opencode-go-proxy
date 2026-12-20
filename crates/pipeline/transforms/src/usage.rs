// roadmap: RM-A3
//! Partial tolerant extraction of usage fields per protocol.
//!
//! Implements the extraction points of `docs/specs/core/04-metering.md`:
//! the final usage chunk for Chat Completions, `response.completed` for
//! Responses, `message_delta` for Messages, plus non-streaming `usage`
//! objects. Extraction reads only the fields in the usage record schema;
//! it never fails — unparseable or unrecognized payloads yield `None`,
//! and forwarding never depends on the outcome.
//!
//! This module is provider-neutral per `docs/architecture/07-provider-plugging.md`:
//! it extracts protocol-native token fields and the model only. Provider-specific
//! payload extensions (cost blocks, normalized token fallbacks, allowance) are
//! the provider adapter's behavior and arrive through the [`UsageExtension`]
//! port — the pipeline never names a provider.

use std::sync::Arc;

use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, SseEvent, UsageObservation};
use serde_json::Value;

/// Token fields a provider extension fills when the protocol-native payload
/// does not carry them. Native fields always win; a fill applies only when
/// the native field is absent.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TokenFills {
    /// Fill for input tokens.
    pub input: Option<u64>,
    /// Fill for output tokens.
    pub output: Option<u64>,
    /// Fill for reasoning tokens.
    pub reasoning: Option<u64>,
    /// Fill for cache-read tokens.
    pub cache_read: Option<u64>,
    /// Fill for cache-write tokens.
    pub cache_write: Option<u64>,
}

/// Provider cost fields resolved after token extraction. Cost keeps the exact
/// decimal lexeme observed or computed (`arbitrary_precision` parse) so
/// floating point never enters metering.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CostFields {
    /// The exact decimal cost lexeme, upstream-reported or price-computed.
    pub cost_lexeme: Option<String>,
    /// The upstream billing source when the provider reports one.
    pub billing_source: Option<String>,
    /// The exact decimal allowance-consumption lexeme.
    pub allowance_lexeme: Option<String>,
}

/// Provider-specific usage extraction behavior, implemented once per provider
/// adapter per `docs/architecture/07-provider-plugging.md`.
///
/// Both methods are pure functions of the wire payload plus already-extracted
/// facts; implementations never perform I/O. The default implementations
/// yield the identity pipe: no fills, no cost fields.
pub trait UsageExtension: Send + Sync {
    /// Extracts provider token fills for fields the native payload lacks.
    fn fill_tokens(&self, _usage: &Value, _native: &ObservedTokens) -> TokenFills {
        TokenFills::default()
    }

    /// Resolves provider cost fields after token extraction. `tokens` is the
    /// final post-merge set (native first, fills applied), so price-list
    /// providers can compute cost without re-deriving extraction.
    fn cost_fields(
        &self,
        _usage: &Value,
        _model: Option<&str>,
        _tokens: &ObservedTokens,
    ) -> CostFields {
        CostFields::default()
    }
}

/// Shared handle to one provider usage extension.
pub type SharedUsageExtension = Arc<dyn UsageExtension>;

/// Extracts a usage observation from one SSE event, if it carries terminal
/// usage for the protocol.
///
/// The observation model is the request model when one was supplied: per
/// `docs/specs/core/04-metering.md` the model source is the request body,
/// and several response payloads (Anthropic `message_delta` among them)
/// never carry a model field at all.
pub(crate) fn extract_from_event(
    protocol: ProtocolFamily,
    event: &SseEvent,
    request_model: Option<&str>,
    extension: Option<&SharedUsageExtension>,
) -> Option<UsageObservation> {
    let data: Value = serde_json::from_slice(event.data()).ok()?;
    let type_field = data.get("type").and_then(Value::as_str);
    let is_type = |want: &str| event.event() == Some(want) || type_field == Some(want);
    match protocol {
        ProtocolFamily::AnthropicMessages if is_type("message_delta") => {
            let usage = data.get("usage")?;
            build(protocol, model_of(&data), request_model, usage, extension)
        }
        ProtocolFamily::OpenAiResponses
            if is_type("response.completed") || is_type("response.incomplete") =>
        {
            let response = data.get("response")?;
            let usage = response.get("usage")?;
            build(
                protocol,
                model_of(response),
                request_model,
                usage,
                extension,
            )
        }
        ProtocolFamily::OpenAiChatCompletions => {
            // Intermediate chunks carry `"usage": null` or no usage key at
            // all; `[DONE]` never parses as JSON above.
            let usage = data.get("usage").filter(|u| u.is_object())?;
            build(protocol, model_of(&data), request_model, usage, extension)
        }
        _ => None,
    }
}

/// Extracts a usage observation from a non-streaming response body chunk,
/// if the chunk is one complete JSON response object carrying usage.
///
/// Multi-chunk reassembly is the caller's concern (`EgressMetering`
/// accumulates bounded body bytes); partial JSON yields `None` and forwarding
/// never depends on the outcome.
pub(crate) fn extract_from_body(
    protocol: ProtocolFamily,
    body: &[u8],
    request_model: Option<&str>,
    extension: Option<&SharedUsageExtension>,
) -> Option<UsageObservation> {
    let data: Value = serde_json::from_slice(body).ok()?;
    let marker_matches = match protocol {
        ProtocolFamily::AnthropicMessages => {
            data.get("type").and_then(Value::as_str) == Some("message")
        }
        ProtocolFamily::OpenAiResponses => {
            data.get("object").and_then(Value::as_str) == Some("response")
        }
        ProtocolFamily::OpenAiChatCompletions => {
            data.get("object").and_then(Value::as_str) == Some("chat.completion")
        }
    };
    if !marker_matches {
        return None;
    }
    let usage = data.get("usage").filter(|u| u.is_object())?;
    build(protocol, model_of(&data), request_model, usage, extension)
}

fn model_of(payload: &Value) -> Option<String> {
    payload
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn build(
    protocol: ProtocolFamily,
    response_model: Option<String>,
    request_model: Option<&str>,
    usage: &Value,
    extension: Option<&SharedUsageExtension>,
) -> Option<UsageObservation> {
    if !usage.is_object() {
        return None;
    }
    // The request model is authoritative; the response payload model only
    // fills in when the request model was never captured.
    let model = request_model.map(str::to_owned).or(response_model);
    let native = extract_native_tokens(protocol, usage);
    let fills = extension.map_or_else(TokenFills::default, |e| e.fill_tokens(usage, &native));
    let tokens = ObservedTokens::new(
        native.input().or(fills.input),
        native.output().or(fills.output),
        native.reasoning().or(fills.reasoning),
        native.cache_read().or(fills.cache_read),
        native.cache_write().or(fills.cache_write),
    );
    let cost_fields = extension.map_or_else(CostFields::default, |e| {
        e.cost_fields(usage, model.as_deref(), &tokens)
    });
    Some(UsageObservation::new(
        protocol,
        model,
        tokens,
        cost_fields
            .cost_lexeme
            .map(ObservedCost::from_decimal_lexeme),
        cost_fields.billing_source,
        cost_fields
            .allowance_lexeme
            .map(ObservedCost::from_decimal_lexeme),
    ))
}

/// Extracts protocol-native token fields only. Provider-specific normalized
/// token blocks are the provider extension's concern, never this function's.
fn extract_native_tokens(protocol: ProtocolFamily, usage: &Value) -> ObservedTokens {
    let native = NativeTokenPaths::for_protocol(protocol);
    ObservedTokens::new(
        native.input.lookup(usage),
        native.output.lookup(usage),
        native.reasoning.lookup(usage),
        native.cache_read.lookup(usage),
        native.cache_write.lookup(usage),
    )
}

/// Dot-separated lookup path into nested usage details objects.
enum NativePath {
    Top(&'static str),
    Nested(&'static str, &'static str),
    Missing,
}

impl NativePath {
    fn lookup(&self, usage: &Value) -> Option<u64> {
        match self {
            Self::Top(key) => usage.get(key).and_then(Value::as_u64),
            Self::Nested(outer, inner) => usage
                .get(outer)
                .and_then(|v| v.get(inner))
                .and_then(Value::as_u64),
            Self::Missing => None,
        }
    }
}

struct NativeTokenPaths {
    input: NativePath,
    output: NativePath,
    reasoning: NativePath,
    cache_read: NativePath,
    cache_write: NativePath,
}

impl NativeTokenPaths {
    fn for_protocol(protocol: ProtocolFamily) -> Self {
        match protocol {
            ProtocolFamily::AnthropicMessages => Self {
                input: NativePath::Top("input_tokens"),
                output: NativePath::Top("output_tokens"),
                reasoning: NativePath::Missing,
                cache_read: NativePath::Top("cache_read_input_tokens"),
                cache_write: NativePath::Top("cache_creation_input_tokens"),
            },
            ProtocolFamily::OpenAiResponses => Self {
                input: NativePath::Top("input_tokens"),
                output: NativePath::Top("output_tokens"),
                reasoning: NativePath::Nested("output_tokens_details", "reasoning_tokens"),
                cache_read: NativePath::Nested("input_tokens_details", "cached_tokens"),
                cache_write: NativePath::Missing,
            },
            ProtocolFamily::OpenAiChatCompletions => Self {
                input: NativePath::Top("prompt_tokens"),
                output: NativePath::Top("completion_tokens"),
                reasoning: NativePath::Nested("completion_tokens_details", "reasoning_tokens"),
                cache_read: NativePath::Nested("prompt_tokens_details", "cached_tokens"),
                cache_write: NativePath::Missing,
            },
        }
    }
}
