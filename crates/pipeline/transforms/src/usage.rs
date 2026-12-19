//! Partial tolerant extraction of usage fields per protocol.
//!
//! Implements the extraction points of `docs/specs/core/04-metering.md`:
//! the final usage chunk for Chat Completions, `response.completed` for
//! Responses, `message_delta` for Messages, plus non-streaming `usage`
//! objects. Extraction reads only the fields in the usage record schema;
//! it never fails — unparseable or unrecognized payloads yield `None`,
//! and forwarding never depends on the outcome.
//!
//! Cost keeps the exact decimal lexeme observed on the wire
//! (`arbitrary_precision` parse) so floating point never enters metering.
//!
//! Token precedence: protocol-native usage fields first, then the normalized
//! `usage.opencode.tokens` block fills fields still absent. `cache_write`
//! sums `cache_write_5m` and `cache_write_1h` when only the split buckets
//! are reported.

use ocp_pipeline_core::{ObservedCost, ObservedTokens, ProtocolFamily, SseEvent, UsageObservation};
use serde_json::Value;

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
) -> Option<UsageObservation> {
    let data: Value = serde_json::from_slice(event.data()).ok()?;
    let type_field = data.get("type").and_then(Value::as_str);
    let is_type = |want: &str| event.event() == Some(want) || type_field == Some(want);
    match protocol {
        ProtocolFamily::AnthropicMessages if is_type("message_delta") => {
            let usage = data.get("usage")?;
            build(protocol, model_of(&data), request_model, usage)
        }
        ProtocolFamily::OpenAiResponses if is_type("response.completed") => {
            let response = data.get("response")?;
            let usage = response.get("usage")?;
            build(protocol, model_of(response), request_model, usage)
        }
        ProtocolFamily::OpenAiChatCompletions => {
            // Intermediate chunks carry `"usage": null` or no usage key at
            // all; `[DONE]` never parses as JSON above.
            let usage = data.get("usage").filter(|u| u.is_object())?;
            build(protocol, model_of(&data), request_model, usage)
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
    build(protocol, model_of(&data), request_model, usage)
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
) -> Option<UsageObservation> {
    if !usage.is_object() {
        return None;
    }
    // The request model is authoritative; the response payload model only
    // fills in when the request model was never captured.
    let model = request_model.map(str::to_owned).or(response_model);
    let opencode = usage.get("opencode");
    let oc_tokens = opencode.and_then(|oc| oc.get("tokens"));
    let tokens = extract_tokens(protocol, usage, oc_tokens);
    let billing_source = opencode
        .and_then(|oc| oc.get("billing_source"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let oc_cost = opencode.and_then(|oc| oc.get("cost")).and_then(cost_lexeme);
    let top_cost = usage.get("cost").and_then(cost_lexeme);
    let list_cost = opencode
        .and_then(|oc| oc.get("list_cost"))
        .and_then(cost_lexeme);
    let cost = resolve_cost(oc_cost, top_cost, list_cost, billing_source.as_deref())
        .map(|lexeme| ObservedCost::from_decimal_lexeme(lexeme.to_owned()));
    let allowance = opencode
        .and_then(|oc| oc.get("allowance"))
        .and_then(cost_lexeme)
        .map(|lexeme| ObservedCost::from_decimal_lexeme(lexeme.to_owned()));
    Some(UsageObservation::new(
        protocol,
        model,
        tokens,
        cost,
        billing_source,
        allowance,
    ))
}

/// Renders a JSON number as its exact observed lexeme.
fn cost_lexeme(value: &Value) -> Option<&str> {
    match value {
        Value::Number(number) => Some(number.as_str()),
        _ => None,
    }
}

/// Whether a decimal lexeme carries any non-zero digit — `"0"`, `"0.0"`, and
/// `"0.00"` are all zero regardless of formatting.
fn lexeme_nonzero(lexeme: &str) -> bool {
    lexeme.bytes().any(|b| (b'1'..=b'9').contains(&b))
}

/// Resolves the recorded cost per `docs/specs/core/04-metering.md` cost
/// normalization rule 1: the first non-zero of `opencode.cost` then top-level
/// `cost` wins; under subscription billing (`go`/`go-plus`) a zero `cost` is a
/// billing-routing artifact rather than consumption truth, so a non-zero
/// `list_cost` is recorded instead. Under `free`/`byok` or absent billing
/// source the zero is truthful and the plain fallback chain applies.
fn resolve_cost<'a>(
    oc_cost: Option<&'a str>,
    top_cost: Option<&'a str>,
    list_cost: Option<&'a str>,
    billing_source: Option<&str>,
) -> Option<&'a str> {
    for candidate in [oc_cost, top_cost].into_iter().flatten() {
        if lexeme_nonzero(candidate) {
            return Some(candidate);
        }
    }
    let subscription = matches!(billing_source, Some("go") | Some("go-plus"));
    if subscription && let Some(list) = list_cost.filter(|l| lexeme_nonzero(l)) {
        return Some(list);
    }
    oc_cost.or(top_cost).or(list_cost)
}

fn extract_tokens(
    protocol: ProtocolFamily,
    usage: &Value,
    oc_tokens: Option<&Value>,
) -> ObservedTokens {
    let native = NativeTokenPaths::for_protocol(protocol);
    let pick = |native_path: NativePath, oc_key: &str| {
        native_path.lookup(usage).or_else(|| {
            oc_tokens
                .and_then(|t| t.get(oc_key))
                .and_then(Value::as_u64)
        })
    };
    let cache_write = pick(native.cache_write, "cache_write").or_else(|| {
        let write_5m = oc_tokens
            .and_then(|t| t.get("cache_write_5m"))
            .and_then(Value::as_u64);
        let write_1h = oc_tokens
            .and_then(|t| t.get("cache_write_1h"))
            .and_then(Value::as_u64);
        match (write_5m, write_1h) {
            (None, None) => None,
            (a, b) => Some(a.unwrap_or(0) + b.unwrap_or(0)),
        }
    });
    ObservedTokens::new(
        pick(native.input, "input"),
        pick(native.output, "output"),
        pick(native.reasoning, "reasoning"),
        pick(native.cache_read, "cache_read"),
        cache_write,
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
